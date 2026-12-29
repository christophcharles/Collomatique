//! The collomatique-ilp crate contains the code of collomatique
//! pertaining to representing Integer Linear Programming problems
//! pertinent for the collomatique algorithm.
//!
//! ILP problems (or MILP problems for Mixed-ILP) are linear problems
//! containing equations and inequations with several unknown variables.
//! There are of the form:
//!
//! a<sub>11</sub> x<sub>1</sub> + a<sub>12</sub> x<sub>2</sub> + a<sub>13</sub> x<sub>3</sub> + ... <= b<sub>1</sub>\
//! a<sub>21</sub> x<sub>1</sub> + a<sub>22</sub> x<sub>2</sub> + a<sub>23</sub> x<sub>3</sub> + ... <= b<sub>2</sub>\
//! ...
//!
//! The a<sub>ij</sub> are coefficients and the b<sub>i</sub> are fixed values. The unknown variables are denoted
//! x<sub>i</sub> in the previous equations.
//! The equations are equalities or (large) inequalities.
//!
//! On top of these equations, we add possibles ranges for the various variables :
//!
//! m<sub>1</sub> <= x<sub>1</sub> <= M<sub>1</sub>\
//! m<sub>2</sub> <= x<sub>2</sub> <= M<sub>2</sub>\
//! ...
//!
//! and a (linear) objective function that we try to minimize or maximize :
//!
//! c<sub>1</sub> x<sub>1</sub> + c<sub>2</sub> x<sub>2</sub> + c<sub>3</sub> x<sub>3</sub> + ...
//!
//! where the c<sub>i</sub> are fixed coefficients.
//!
//! Such a type of problem is called a Linear Programming (LP) problem.
//!
//! An Integer Linear Programming (ILP) problem adds the requirement that all (or only some of
//! them for a Mixed-ILP problem) the variables are integers.
//!
//! It turns out that a lot of problems can be represented this way (See the wikipedia page: <https://en.wikipedia.org/wiki/Integer_programming>).
//! In fact, such a problem is NP-hard and so, solving it means we can solve any NP problem.
//!
//! This covers a *lot* of problems. But in our case, it is particularly suited to the representation of
//! scheduling problems (see for instance <https://doi.org/10.1016/S0377-2217(03)00095-X>, <https://doi.org/10.1007/s11750-015-0366-z> or
//! <https://doi.org/10.1016/j.ejor.2012.11.029>). Though it is not the only way to solve our colloscope problem, it is the one we chose
//! and this crate contains only the mathematical tools for it.
//!
//! There are already a few crates to represent ILP problems in Rust, most notably good_lp (<https://docs.rs/good_lp/latest/good_lp/>).
//! There are also crates for solving ILP problems either with their own implementation of an algorithm, for instance microlp
//! <https://docs.rs/microlp/latest/microlp/>, or as interfaces to code in other languages (usually in C or C++), for instance
//! highs <https://docs.rs/highs/latest/highs/> and coinc_cbc <https://docs.rs/coin_cbc/latest/coin_cbc/>.
//!
//! We don't try to reinvent the wheel here. In fact, we do use such crates as backend. However, this crate was developed to serve two other goals:
//! - to have an internal representation with more generic variable names that is easier to handler in the main collomatique code.
//! - to have a possibility to simply check if a possible solution is indeed a solution without calling a solver. And in case it is not
//!   a solution to be able to trace which constraints are not satisfied.
//!
//! The normal workflow with this crate is to start with a [ProblemBuilder]. Once the [Problem] is build
//! we can solve it using a [solvers::Solver].
//! Alternatively, we can build a configuration using [ConfigData] and [Config] and use [Config::blame] to
//! find out which constraints are not satisfied.
//!
//! Let's now discuss a somewhat complete example.
//!
//! Example
//! ---
//!
//! We have two student groups X and Y.
//! They must both attend exactly once two different courses (1 and 2)
//! on the span of two weeks.
//! But the courses happen simultaneously.
//!
//! This means we must fill a timetable of the following form:
//! |          | Week 1 | Week 2 |
//! |----------|--------|--------|
//! | Course 1 |        |        |
//! | Course 2 |        |        |
//!
//! by putting an x or a y in each cell.
//!
//! We represent this with 8 boolean variables.
//! The variable `xij` is 1 if X is written in the cell on the line i and column j, 0 otherwise.
//! The same pattern is used for `yij`.
//!
//! We have three broad conditions :
//! - We should not put an X and a Y in the same cell. But a cell can possibly be empty.
//!   This means that for all i and j, we have `xij + yij <= 1`.
//! - We should not put two Xs or two Ys in the same column (but column could have zero).
//!   This means that for all j, we should have `x1j + x2j <= 1` and the same for the `yij`.
//! - We must put exactly one X and one Y on each line.
//!   This means that `xi1 + xi2 = 1` for all i and the same for the group Y.
//!
//! Additionally, we will prefer having group X in course 1 on week 1 by using an objective function.
//! We just use the expression `x11` which is indeed linear. If we maximize it, this should
//! value having gorup X in course 1 on week 1 rather than not.
//!
//! ```
//! # use collomatique_ilp::{ProblemBuilder, LinExpr, Variable, ObjectiveSense, Objective};
//! let x11 = LinExpr::<String>::var("x11"); // Group X has course 1 on week 1
//! let x12 = LinExpr::<String>::var("x12"); // Group X has course 1 on week 2
//! let x21 = LinExpr::<String>::var("x21"); // Group X has course 2 on week 1
//! let x22 = LinExpr::<String>::var("x22"); // Group X has course 2 on week 2
//!
//! let y11 = LinExpr::<String>::var("y11"); // Group Y has course 1 on week 1
//! let y12 = LinExpr::<String>::var("y12"); // Group Y has course 1 on week 2
//! let y21 = LinExpr::<String>::var("y21"); // Group Y has course 2 on week 1
//! let y22 = LinExpr::<String>::var("y22"); // Group Y has course 2 on week 2
//!
//! let one = LinExpr::<String>::constant(1.0); // Constant for easier writing of constraints
//!
//! let pb = ProblemBuilder::<String, String>::new()
//!     .set_variables([
//!         ("x11", Variable::binary()),
//!         ("x12", Variable::binary()),
//!         ("x21", Variable::binary()),
//!         ("x22", Variable::binary())
//!     ])
//!     .set_variables([
//!         ("y11", Variable::binary()),
//!         ("y12", Variable::binary()),
//!         ("y21", Variable::binary()),
//!         ("y22", Variable::binary())
//!     ])
//!     // Both class should not attend a course at the same time
//!     .add_constraints([
//!         ((&x11 + &y11).leq(&one), "At most one group in course 1 on week 1"),
//!         ((&x12 + &y12).leq(&one), "At most one group in course 1 on week 2"),
//!         ((&x21 + &y21).leq(&one), "At most one group in course 2 on week 1"),
//!         ((&x22 + &y22).leq(&one), "At most one group in course 2 on week 2")
//!     ])
//!     // Each class should not attend more than one course at a given time
//!     .add_constraints([
//!         ((&x11 + &x21).leq(&one), "At most one course for group X on week 1"),
//!         ((&x12 + &x22).leq(&one), "At most one course for group X on week 2"),
//!         ((&y11 + &y21).leq(&one), "At most one course for group Y on week 1"),
//!         ((&y12 + &y22).leq(&one), "At most one course for group Y on week 2")
//!     ])
//!     // Each class must complete each course exactly once
//!     .add_constraints([
//!         ((&x11 + &x12).eq(&one), "Group X should have course 1 exactly once"),
//!         ((&x21 + &x22).eq(&one), "Group X should have course 2 exactly once"),
//!         ((&y11 + &y12).eq(&one), "Group Y should have course 1 exactly once"),
//!         ((&y21 + &y22).eq(&one), "Group Y should have course 2 exactly once")
//!     ])
//!     // Objective function : prefer group X in course 1 on week 1
//!     .set_objective(Objective::new(x11.clone(), ObjectiveSense::Maximize))
//!     .build()
//!     .unwrap();
//!
//! // Now pb represents our ILP problem. We can solve it using a solver
//! # use collomatique_ilp::solvers;
//! let solver = solvers::collo_highs::ColloHighsSolver::new();
//!
//! use solvers::{Solver, SolverModel};
//! // SolverModel::solve returns None when there is no solution
//! let config = solver.build_model(&pb).solve().expect("There should be a solution");
//!
//! // Now config is the optimal solution. We can prob it/
//! // Because Group X should have course 1 on week 1 (this is prefered by the objective function)
//! // Group Y should have course 2 the same week. Let's check that:
//! assert_eq!(config.get("y21"), Some(1.0));
//! ```

pub mod int_linexpr;
pub mod linexpr;
pub mod mat_repr;
pub mod objectives;
pub mod problem_desc;
pub mod solvers;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use thiserror::Error;

pub use int_linexpr::{IntConstraint, IntLinExpr, NonIntegerError};
pub use linexpr::{Constraint, LinExpr};
pub use objectives::{Objective, ObjectiveSense};
pub use problem_desc::{
    ConstraintDesc, ObjectiveDesc, ProblemDesc, config_data_to_hint, solution_to_config_data,
};

use mat_repr::{ConfigRepr, ProblemRepr};

/// Tolerance for 0 checking on f64
///
/// Computation with f64 can lead, because
/// of rounding errors, to small values that really should be
/// zero.
///
/// In Collomatique, most values are integers.
/// So, using a small threshold can solve this kind of problems
///
/// Of course, there is also a bad consequence:
/// a configuration might be detected as valid when it isn't.
pub const TOLERANCE: f64 = 0.00001;

/// Tests for positivity with [TOLERANCE].
///
/// Tests if an f64 is positivity (zero is excluded)
/// but does so taking into account the [TOLERANCE].
pub fn f64_is_positive(v: f64) -> bool {
    v > TOLERANCE
}

/// Tests for zero with [TOLERANCE].
///
/// Tests if an f64 is zero
/// but does so taking into account the [TOLERANCE].
pub fn f64_is_zero(v: f64) -> bool {
    v.abs() <= TOLERANCE
}

/// Tests for equality with [TOLERANCE].
///
/// Tests if two f64 are equals
/// but does so taking into account the [TOLERANCE].
pub fn f64_equals(v1: f64, v2: f64) -> bool {
    f64_is_zero(v1 - v2)
}

/// Tests if `v1 > v2` with [TOLERANCE].
pub fn f64_gt(v1: f64, v2: f64) -> bool {
    v1 > v2 + TOLERANCE
}

/// Tests if `v1 < v2` with [TOLERANCE].
pub fn f64_lt(v1: f64, v2: f64) -> bool {
    v1 < v2 - TOLERANCE
}

/// Default matrix representation for [Problem].
///
/// In most cases, the default representation is just fine
/// and there is no reason to change it.
///
/// By default, we use a sparse matrix representation (based on [sprs] as a backend).
/// This is well-suited to typical scheduling problems, and in particular to
/// the problems we try to solve in Collomatique.
/// See [mat_repr] for more information.
pub type DefaultRepr<V> = mat_repr::sparse::SprsProblem<V>;

/// Trait for displayable, comparable, clonable, sendable data
///
/// The code is using generics to allow for specialized types. So it is for instance
/// possible to use enums for variable names or constraint descriptions.
///
/// We use this trait to check that indeed some basic properties are garanteed.
pub trait UsableData:
    std::fmt::Debug + std::hash::Hash + PartialEq + Eq + Clone + Send + Sync
{
}

impl<T: std::fmt::Debug + std::hash::Hash + PartialEq + Eq + Clone + Send + Sync> UsableData for T {}

/// Complete description of the possible range of values for a variable.
///
/// The description is built using a builder pattern by starting with a call to
/// [Variable::integer], [Variable::binary] or [Variable::continuous].
/// By default, there are no other constraints on the range of possible values
/// (except those implied by the type of variable - for instance a binary variable is
/// always bigger than 0 and less than 1).
///
/// Further constraints can be imposed with [Variable::min] and [Variable::max].
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Variable {
    integer_var: bool,
    min: Option<ordered_float::OrderedFloat<f64>>,
    max: Option<ordered_float::OrderedFloat<f64>>,
}

impl std::fmt::Display for Variable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let var_type = if self.integer_var {
            "int"
        } else {
            "continuous"
        };

        match (self.min, self.max) {
            (Some(mi), Some(ma)) => {
                write!(f, "{} [{},{}]", var_type, mi, ma)?;
            }
            (None, Some(ma)) => {
                write!(f, "{} ]-oo,{}]", var_type, ma)?;
            }
            (Some(mi), None) => {
                write!(f, "{} [{},+oo[", var_type, mi)?;
            }
            (None, None) => {
                write!(f, "{} ]-oo,+oo[", var_type)?;
            }
        }
        Ok(())
    }
}

impl Default for Variable {
    /// By default, a variable is continuous without any range restriction.
    fn default() -> Self {
        Variable {
            integer_var: false,
            min: None,
            max: None,
        }
    }
}

impl Variable {
    /// Builds the description of an integer variable.
    ///
    /// The range of possible values can be restricted using
    /// [Variable::min] and [Variable::max].
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::integer();
    /// assert_eq!(var_desc.is_integer(), true);
    /// ```
    pub fn integer() -> Self {
        Variable {
            integer_var: true,
            min: None,
            max: None,
        }
    }

    /// Builds the description of a binary variable.
    ///
    /// A binary variable is an integer variable which is only allowed to be 0 or 1.
    /// In practice, this is just an integer variable with a minimum value of 0
    /// and a maximum value of 0.
    ///
    /// So this functions is just a helper function.
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::binary();
    /// assert_eq!(var_desc, Variable::integer().min(0.0).max(1.0));
    /// ```
    pub fn binary() -> Self {
        Variable {
            integer_var: true,
            min: Some(ordered_float::OrderedFloat(0.0)),
            max: Some(ordered_float::OrderedFloat(1.0)),
        }
    }

    /// Builds the description of an unsigned (non-negative) integer.
    ///
    /// This is a helper function. It is equivalent to calling [Variable::integer]
    /// and then [Variable::min].
    ///
    /// So this functions is just a helper function.
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::uinteger();
    /// assert_eq!(var_desc, Variable::integer().min(0.0));
    /// ```
    pub fn uinteger() -> Self {
        Variable {
            integer_var: true,
            min: Some(ordered_float::OrderedFloat(0.0)),
            max: None,
        }
    }

    /// Builds the description of a continuous (real) variable.
    ///
    /// The range of possible values can be restricted using
    /// [Variable::min] and [Variable::max].
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::continuous();
    /// assert_eq!(var_desc.is_integer(), false);
    /// ```
    pub fn continuous() -> Self {
        Variable {
            integer_var: false,
            min: None,
            max: None,
        }
    }

    /// Builds the description of a continuous (real) non-negative variable.
    ///
    /// This is a helper function. It is equivalent to calling [Variable::continuous]
    /// and then [Variable::min].
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::non_negative();
    /// assert_eq!(var_desc, Variable::continuous().min(0.0));
    /// ```
    pub fn non_negative() -> Self {
        Variable {
            integer_var: false,
            min: Some(ordered_float::OrderedFloat(0.0)),
            max: None,
        }
    }

    /// Builds the description of a continuous (real) non-positive variable.
    ///
    /// This is a helper function. It is equivalent to calling [Variable::continuous]
    /// and then [Variable::max].
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::non_positive();
    /// assert_eq!(var_desc, Variable::continuous().max(0.0));
    /// ```
    pub fn non_positive() -> Self {
        Variable {
            integer_var: false,
            min: None,
            max: Some(ordered_float::OrderedFloat(0.0)),
        }
    }

    /// Sets a minimum bound for a variable.
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::continuous().min(0.0);
    /// // var_desc describes a positive continuous variable.
    ///
    /// assert_eq!(var_desc.get_min(), Some(0.0));
    /// ```
    ///
    /// This function can be chained with [Variable::max] to set
    /// a range of possible values.
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::continuous().min(0.0).max(42.0);
    /// // var_desc describes a variable that takes its values in [0,42].
    ///
    /// assert_eq!(var_desc.get_min(), Some(0.0));
    /// assert_eq!(var_desc.get_max(), Some(42.0));
    /// ```
    pub fn min(mut self, m: f64) -> Self {
        self.min = Some(ordered_float::OrderedFloat(m));
        self
    }

    /// Sets a maximum bound for a variable.
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::continuous().max(0.0);
    /// // var_desc describes a negative continuous variable.
    ///
    /// assert_eq!(var_desc.get_max(), Some(0.0));
    /// ```
    ///
    /// This function can be chained with [Variable::min] to set
    /// a range of possible values.
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let var_desc = Variable::continuous().max(0.0).min(-1.0);
    /// // var_desc describes a variable that takes its values in [-1,0].
    ///
    /// assert_eq!(var_desc.get_min(), Some(-1.0));
    /// assert_eq!(var_desc.get_max(), Some(0.0));
    /// ```
    pub fn max(mut self, m: f64) -> Self {
        self.max = Some(ordered_float::OrderedFloat(m));
        self
    }

    /// Returns whether the variable is an integer.
    ///
    /// Non-integer variables are continuous.
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let continuous_var = Variable::continuous();
    /// let integer_var = Variable::integer();
    ///
    /// assert_eq!(continuous_var.is_integer(), false);
    /// assert_eq!(integer_var.is_integer(), true);
    /// ```
    pub fn is_integer(&self) -> bool {
        self.integer_var
    }

    /// Returns whether the variable is binary, i.e. an integer variable bounded to `[0, 1]`.
    ///
    /// This is exactly the shape produced by [`Variable::binary`].
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// assert_eq!(Variable::binary().is_binary(), true);
    /// assert_eq!(Variable::integer().min(0.0).max(1.0).is_binary(), true);
    /// assert_eq!(Variable::integer().min(0.0).max(5.0).is_binary(), false);
    /// assert_eq!(Variable::continuous().min(0.0).max(1.0).is_binary(), false);
    /// assert_eq!(Variable::integer().is_binary(), false);
    /// ```
    pub fn is_binary(&self) -> bool {
        self.integer_var && self.get_min() == Some(0.0) && self.get_max() == Some(1.0)
    }

    /// Returns the minimum bound of the variable.
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let desc_var = Variable::continuous().min(0.0);
    ///
    /// assert_eq!(desc_var.get_min(), Some(0.0));
    /// ```
    ///
    /// If no minimum bound was set, returns None.
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let desc_var = Variable::continuous();
    ///
    /// assert_eq!(desc_var.get_min(), None);
    /// ```
    pub fn get_min(&self) -> Option<f64> {
        self.min.map(|x| x.into_inner())
    }

    /// Returns the maximum bound of the variable.
    ///
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let desc_var = Variable::continuous().max(42.0);
    ///
    /// assert_eq!(desc_var.get_max(), Some(42.0));
    /// ```
    ///
    /// If no maximum bound was set, returns None.
    /// ```
    /// # use collomatique_ilp::Variable;
    /// let desc_var = Variable::continuous();
    ///
    /// assert_eq!(desc_var.get_max(), None);
    /// ```
    pub fn get_max(&self) -> Option<f64> {
        self.max.map(|x| x.into_inner())
    }

    /// Checks if a value is consistent with the Variable
    ///
    ///
    pub fn checks_value(&self, value: f64) -> bool {
        if f64::is_nan(value) || f64::is_infinite(value) {
            return false;
        }

        if self.is_integer() && !f64_equals(value, value.round()) {
            return false;
        }

        if let Some(m) = self.max
            && f64_gt(value, m.0)
        {
            return false;
        }

        if let Some(m) = self.min
            && f64_lt(value, m.0)
        {
            return false;
        }

        true
    }
}

/// Problem builder
///
/// This is the builder for [Problem].
/// To build a problem, start with [ProblemBuilder::new].
///
/// Then, add the various constraints with [ProblemBuilder::add_constraint]
/// or [ProblemBuilder::add_constraints].
///
/// Don't forget to declare the variables with [ProblemBuilder::set_variable] or [ProblemBuilder::set_variables].
///
/// Each variable used either by a constraint or by the objective function must be declared. This is necessary
/// as each variable type and range must be specified. This is also used as a consistency check.
///
/// You can optionally specify an objective function with [ProblemBuilder::set_objective].
///
/// Once the problem is fully specified, you can call [ProblemBuilder::build]. This will return a [Problem] struct
/// that you can use with a solver.
///
/// Here is an example usage defining a very simple schedule problem :
/// ---
/// We have two student groups X and Y.
/// They must both attend exactly once two different courses (1 and 2)
/// on the span of two weeks.
/// But the courses happen simultaneously.
///
/// This means we must fill a timetable of the following form:
/// |          | Week 1 | Week 2 |
/// |----------|--------|--------|
/// | Course 1 |        |        |
/// | Course 2 |        |        |
///
/// by putting an x or a y in each cell.
///
/// We represent this with 8 boolean variables.
/// The variable `xij` is 1 if X is written in the cell on the line i and column j, 0 otherwise.
/// The same pattern is used for `yij`.
///
/// We have three broad conditions :
/// - We should not put an X and a Y in the same cell. But a cell can possibly be empty.
///   This means that for all i and j, we have `xij + yij <= 1`.
/// - We should not put two Xs or two Ys in the same column (but column could have zero).
///   This means that for all j, we should have `x1j + x2j <= 1` and the same for the `yij`.
/// - We must put exactly one X and one Y on each line.
///   This means that `xi1 + xi2 = 1` for all i and the same for the group Y.
///
/// Additionally, we will prefer having group X in course 1 on week 1 by using an objective function.
/// We just use the expression `x11` which is indeed linear. If we maximize it, this should
/// value having gorup X in course 1 on week 1 rather than not.
///
/// ```
/// # use collomatique_ilp::{ProblemBuilder, LinExpr, Variable, ObjectiveSense, Objective};
/// let x11 = LinExpr::<String>::var("x11"); // Group X has course 1 on week 1
/// let x12 = LinExpr::<String>::var("x12"); // Group X has course 1 on week 2
/// let x21 = LinExpr::<String>::var("x21"); // Group X has course 2 on week 1
/// let x22 = LinExpr::<String>::var("x22"); // Group X has course 2 on week 2
///
/// let y11 = LinExpr::<String>::var("y11"); // Group Y has course 1 on week 1
/// let y12 = LinExpr::<String>::var("y12"); // Group Y has course 1 on week 2
/// let y21 = LinExpr::<String>::var("y21"); // Group Y has course 2 on week 1
/// let y22 = LinExpr::<String>::var("y22"); // Group Y has course 2 on week 2
///
/// let one = LinExpr::<String>::constant(1.0); // Constant for easier writing of constraints
///
/// let pb = ProblemBuilder::<String, String>::new()
///     .set_variables([
///         ("x11", Variable::binary()),
///         ("x12", Variable::binary()),
///         ("x21", Variable::binary()),
///         ("x22", Variable::binary())
///     ])
///     .set_variables([
///         ("y11", Variable::binary()),
///         ("y12", Variable::binary()),
///         ("y21", Variable::binary()),
///         ("y22", Variable::binary())
///     ])
///     // Both class should not attend a course at the same time
///     .add_constraints([
///         ((&x11 + &y11).leq(&one), "At most one group in course 1 on week 1"),
///         ((&x12 + &y12).leq(&one), "At most one group in course 1 on week 2"),
///         ((&x21 + &y21).leq(&one), "At most one group in course 2 on week 1"),
///         ((&x22 + &y22).leq(&one), "At most one group in course 2 on week 2")
///     ])
///     // Each class should not attend more than one course at a given time
///     .add_constraints([
///         ((&x11 + &x21).leq(&one), "At most one course for group X on week 1"),
///         ((&x12 + &x22).leq(&one), "At most one course for group X on week 2"),
///         ((&y11 + &y21).leq(&one), "At most one course for group Y on week 1"),
///         ((&y12 + &y22).leq(&one), "At most one course for group Y on week 2")
///     ])
///     // Each class must complete each course exactly once
///     .add_constraints([
///         ((&x11 + &x12).eq(&one), "Group X should have course 1 exactly once"),
///         ((&x21 + &x22).eq(&one), "Group X should have course 2 exactly once"),
///         ((&y11 + &y12).eq(&one), "Group Y should have course 1 exactly once"),
///         ((&y21 + &y22).eq(&one), "Group Y should have course 2 exactly once")
///     ])
///     // Objective function : prefer group X in course 1 on week 1
///     .set_objective(Objective::new(x11.clone(), ObjectiveSense::Maximize))
///     .build()
///     .unwrap();
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemBuilder<V: UsableData, C: UsableData, P: ProblemRepr<V> = DefaultRepr<V>> {
    constraints: Vec<(Constraint<V>, C)>,
    variables: HashMap<V, Variable>,
    objective: Objective<V>,
    _phantom_data: std::marker::PhantomData<P>,
}

impl<V: UsableData, C: UsableData, P: ProblemRepr<V>> Default for ProblemBuilder<V, C, P> {
    fn default() -> Self {
        ProblemBuilder {
            constraints: Vec::default(),
            variables: HashMap::default(),
            objective: Objective::default(),
            _phantom_data: std::marker::PhantomData,
        }
    }
}

impl<V: UsableData, C: UsableData, P: ProblemRepr<V>> ProblemBuilder<V, C, P> {
    /// Returns a new ProblemBuilder corresponding to an empty ILP problem.
    ///
    /// ```
    /// # use collomatique_ilp::ProblemBuilder;
    /// let problem_builder = ProblemBuilder::<String,String>::new();
    ///
    /// let problem = problem_builder.build().unwrap();
    /// assert!(problem.get_constraints().is_empty());
    /// assert!(problem.get_variables().is_empty());
    /// ```
    ///
    /// This is only a starting point. You can add variables by using [ProblemBuilder::set_variable]
    /// or [ProblemBuilder::set_variables]. You can similarly add constraints with [ProblemBuilder::add_constraint]
    /// or [ProblemBuilder::add_constraints].
    ///
    /// An objective function can also be set with [ProblemBuilder::set_objective].
    ///
    /// Finally, the problem is generated using [ProblemBuilder::build].
    pub fn new() -> Self {
        Self::default()
    }

    /// Converts to a different matrix representation
    ///
    /// To simplify default traits, the builder is associated to a matrix representation.
    /// This functions allows converting the builder to another representation.
    pub fn convert_repr<P2: ProblemRepr<V>>(self) -> ProblemBuilder<V, C, P2> {
        ProblemBuilder {
            constraints: self.constraints,
            variables: self.variables,
            objective: self.objective,
            _phantom_data: std::marker::PhantomData,
        }
    }

    /// Sets the definition of a variable and declares it at the same time.
    ///
    /// This is the primary function (along with [ProblemBuilder::set_variables])
    /// used to declare variables. It takes a name and a description of type [Variable].
    ///
    /// If the variable is already declared, its description is simply overwritten.
    ///
    /// ```
    /// # use collomatique_ilp::{ProblemBuilder, Variable};
    /// let problem = ProblemBuilder::<String,String>::new()
    ///     .set_variable("A", Variable::binary())
    ///     .build()
    ///     .unwrap();
    ///
    /// let variables = problem.get_variables();
    /// assert_eq!(variables.len(), 1);
    /// assert_eq!(variables["A"].is_integer(), true);
    /// assert_eq!(variables["A"].get_min(), Some(0.0));
    /// assert_eq!(variables["A"].get_max(), Some(1.0));
    /// ```
    pub fn set_variable<T: Into<V>>(mut self, name: T, var: Variable) -> Self {
        self.variables.insert(name.into(), var);
        self
    }

    /// Sets the definition of multiple variables and declares them at the same time.
    ///
    /// This function is very similar to [ProblemBuilder::set_variable] but is designed
    /// to allow the declaration of multiple variables at once.
    ///
    /// If a variable is already declared, its description is simply overwritten.
    ///
    /// ```
    /// # use collomatique_ilp::{ProblemBuilder, Variable};
    /// let problem = ProblemBuilder::<String,String>::new()
    ///     .set_variables([
    ///         ("A", Variable::binary()),
    ///         ("B", Variable::integer().min(0.0))
    ///     ])
    ///     .build()
    ///     .unwrap();
    ///
    /// let variables = problem.get_variables();
    /// assert_eq!(variables.len(), 2);
    /// assert_eq!(variables["A"].is_integer(), true);
    /// assert_eq!(variables["A"].get_min(), Some(0.0));
    /// assert_eq!(variables["A"].get_max(), Some(1.0));
    /// assert_eq!(variables["B"].is_integer(), true);
    /// assert_eq!(variables["B"].get_min(), Some(0.0));
    /// assert_eq!(variables["B"].get_max(), None);
    /// ```
    pub fn set_variables<U: Into<V>, T: IntoIterator<Item = (U, Variable)>>(
        mut self,
        vars: T,
    ) -> Self {
        for (name, var) in vars {
            self.variables.insert(name.into(), var);
        }
        self
    }

    /// Add a constraint to the constructed problem
    ///
    /// This is the primary function (along with [ProblemBuilder::add_constraints])
    /// used to add constraints. It takes a constraint (represented with [linexpr::Constraint])
    /// and a description of this constraint (with the generic type C).
    /// ```
    /// # use collomatique_ilp::{ProblemBuilder, Variable, linexpr::LinExpr};
    /// let a = LinExpr::var("A");
    /// let b = LinExpr::var("B");
    ///
    /// let constraint = (a + b).leq(&LinExpr::constant(1.));
    ///
    /// let problem = ProblemBuilder::<String,String>::new()
    ///     .set_variable("A", Variable::binary())
    ///     .set_variable("B", Variable::binary())
    ///     .add_constraint(constraint, "A + B <= 1")
    ///     .build()
    ///     .expect("No undeclared variables");
    ///
    /// let constraints = problem.get_constraints();
    /// assert_eq!(constraints.len(), 1);
    ///
    /// let c = constraints[0].0.clone();
    /// // Displays "1*A + 1*B + (-1) <= 0"
    /// println!("{}", c);
    /// # assert_eq!(format!("{}", c), "1*A + 1*B + (-1) <= 0");
    /// ```
    pub fn add_constraint<T: Into<C>>(mut self, constraint: Constraint<V>, desc: T) -> Self {
        self.constraints.push((constraint, desc.into()));
        self
    }

    /// Add multiple constraints to the constructed problem.
    ///
    /// This function works mostly like [ProblemBuilder::add_constraint] and is
    /// used to add constraints. It takes an iterator over tuples containing constraints (represented with [linexpr::Constraint])
    /// and descriptions of these constraint (with the generic type C).
    ///
    /// ```
    /// # use collomatique_ilp::{ProblemBuilder, Variable, linexpr::LinExpr};
    /// let a = LinExpr::var("A");
    /// let b = LinExpr::var("B");
    /// let c = LinExpr::var("C");
    ///
    /// let c1 = (&a + &b).leq(&LinExpr::constant(1.));
    /// let c2 = (&a + &c).leq(&LinExpr::constant(1.));
    ///
    /// let problem = ProblemBuilder::<String,String>::new()
    ///     .set_variable("A", Variable::binary())
    ///     .set_variable("B", Variable::binary())
    ///     .set_variable("C", Variable::binary())
    ///     .add_constraints([
    ///         (c1, "A + B <= 1"),
    ///         (c2, "A + C <= 1")
    ///     ])
    ///     .build()
    ///     .expect("No undeclared variables");
    ///
    /// let constraints = problem.get_constraints();
    /// assert_eq!(constraints.len(), 2);
    ///
    /// // Displays :
    /// // "1) 1*A + 1*B + (-1) <= 0 (A + B <= 1)"
    /// // "2) 1*A + 1*C + (-1) <= 0 (A + C <= 1)"
    /// for (i,c) in constraints.into_iter().enumerate() {
    ///     println!("{}) {} ({})", i+1, c.0, c.1);
    /// #   if i == 0 {
    /// #       assert_eq!(format!("{}) {} ({})", i+1, c.0, c.1), "1) 1*A + 1*B + (-1) <= 0 (A + B <= 1)");
    /// #   } else {
    /// #       assert_eq!(format!("{}) {} ({})", i+1, c.0, c.1), "2) 1*A + 1*C + (-1) <= 0 (A + C <= 1)");
    /// #   }
    /// }
    /// ```
    pub fn add_constraints<U: Into<C>, T: IntoIterator<Item = (Constraint<V>, U)>>(
        mut self,
        constraints: T,
    ) -> Self {
        for (constraint, desc) in constraints {
            self.constraints.push((constraint, desc.into()));
        }
        self
    }

    /// Set the objective function for the ILP problem
    ///
    /// This function can be used to set an objective function.
    /// An objective function is just a linear expression that must be minimized or maximized.
    ///
    /// As a design choice, the sense must always be specified with the objective function
    /// and this is guaranteed by using the type [Objective] that bundles the linear expression
    /// with an optmization direction.
    ///
    /// Be careful, all variables must be declared.
    ///
    /// ```
    /// # use collomatique_ilp::{ProblemBuilder, Variable, linexpr::LinExpr, ObjectiveSense, Objective};
    /// let a = LinExpr::<String>::var("A");
    /// let b = LinExpr::<String>::var("B");
    ///
    /// let obj_func = a + b;
    /// let obj = Objective::new(obj_func, ObjectiveSense::Maximize);
    ///
    /// let problem = ProblemBuilder::<String,String>::new()
    ///     .set_variable("A", Variable::binary())
    ///     .set_variable("B", Variable::binary())
    ///     .set_objective(obj.clone())
    ///     .build()
    ///     .expect("No undeclared variables");
    ///
    /// assert_eq!(*problem.get_objective(), obj);
    /// ```
    pub fn set_objective(mut self, obj: Objective<V>) -> Self {
        self.objective = obj;
        self
    }
}

/// Possible errors when building a [Problem] when calling [ProblemBuilder::build].
///
/// To build a [Problem], we use a [ProblemBuilder] and end with a call to [ProblemBuilder::build].
/// At this point a few sanity checks are done and some errors might appear.
/// This enum is the error type for these errors.
///
/// All the possible errors correspond to an undeclared variable.
#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum BuildError<V: UsableData, C: UsableData> {
    /// A variable was not declared in a constraint.
    ///
    /// The parameters correspond, in order, to the undeclared variable,
    /// the constraint using it, and the description given of the constraint.
    #[error("Variable {0} is used in constraint {2} ({1}) but not explicitly declared")]
    UndeclaredVariableInConstraint(V, Constraint<V>, C),
    /// A variable was not declared in the objective function.
    ///
    /// The parameters correspond, in order, to the undeclared variable and the objective function.
    #[error("Variable {0} is used in objective function ({1}) but not explicitly declared")]
    UndeclaredVariableInObjFunc(V, LinExpr<V>),
}

/// Result type associated with [BuildError].
///
/// It is returned by [ProblemBuilder::build].
pub type BuildResult<T, V, C> = std::result::Result<T, BuildError<V, C>>;

impl<V: UsableData, C: UsableData, P: ProblemRepr<V>> ProblemBuilder<V, C, P> {
    /// Builds the underlying problem.
    ///
    /// Once you have constructed the problem using [ProblemBuilder::add_constraint],
    /// [ProblemBuilder::add_constraints], declared the variables using [ProblemBuilder::set_variable]
    /// or [ProblemBuilder::set_variables] and optionally defined an objective function with
    /// [ProblemBuilder::set_objective], you can commit the result into a [Problem].
    ///
    /// This function does just that. It does a simple sanity check: all variables that appear in
    /// the constraints and the objective function must be declared.
    ///
    /// If some variable is not declared, it returns an error.
    /// ```should_panic
    /// # use collomatique_ilp::{ProblemBuilder, Variable, linexpr::LinExpr, ObjectiveSense, Objective};
    /// let a = LinExpr::<String>::var("A");
    /// let b = LinExpr::<String>::var("B");
    ///
    /// let obj_func = a.clone();
    /// let c = (&a + &b).leq(&LinExpr::constant(1.));
    ///
    /// let problem = ProblemBuilder::<String,String>::new()
    ///     .add_constraint(c, "A + B <= 1")
    ///     .set_objective(Objective::new(obj_func, ObjectiveSense::Maximize))
    ///     .build()
    ///     .unwrap(); // Panics!
    /// ```
    ///
    /// Otherwise, it returns the constructed problem.
    /// ```
    /// # use collomatique_ilp::{ProblemBuilder, Variable, linexpr::LinExpr, ObjectiveSense, Objective};
    /// let a = LinExpr::<String>::var("A");
    /// let b = LinExpr::<String>::var("B");
    ///
    /// let obj_func = a.clone();
    /// let c = (&a + &b).leq(&LinExpr::constant(1.));
    ///
    /// let problem = ProblemBuilder::<String,String>::new()
    ///     .set_variable("A", Variable::binary())
    ///     .set_variable("B", Variable::binary())
    ///     .add_constraint(c, "A + B <= 1")
    ///     .set_objective(Objective::new(obj_func, ObjectiveSense::Maximize))
    ///     .build()
    ///     .expect("No undeclared variables");
    /// ```
    pub fn build(self) -> BuildResult<Problem<V, C, P>, V, C> {
        // Check that all the variables are declared in constraints
        for (constraint, desc) in &self.constraints {
            if let Some(var) = self.check_variables_in_constraint(constraint) {
                return Err(BuildError::UndeclaredVariableInConstraint(
                    var,
                    constraint.clone(),
                    desc.clone(),
                ));
            }
        }

        // And now in the objective function
        if let Some(var) = self.check_variables_in_expr(self.objective.get_function()) {
            return Err(BuildError::UndeclaredVariableInObjFunc(
                var,
                self.objective.get_function().clone(),
            ));
        }

        let repr = P::new(&self.variables, self.constraints.iter().map(|(x, _)| x));

        Ok(Problem {
            constraints: self.constraints,
            variables: self.variables,
            objective: self.objective,
            repr,
        })
    }

    /// Helper function to check if a constraint has undeclared variables.
    ///
    /// Returns None if no problem is detected, otherwise returns the undeclared variable.
    fn check_variables_in_constraint(&self, constraint: &Constraint<V>) -> Option<V> {
        self.check_variables_in_expr(constraint.get_lhs())
    }

    /// Helper function to check if an expression has undeclared variables.
    ///
    /// Returns None if no problem is detected, otherwise returns the undeclared variable.
    fn check_variables_in_expr(&self, expr: &LinExpr<V>) -> Option<V> {
        expr.variable_refs()
            .find(|var| !self.variables.contains_key(*var))
            .cloned()
    }
}

/// ILP problem
///
/// This data structure represents an ILP problem.
/// You cannot build it directly. It is built through the builder
/// pattern, using [ProblemBuilder].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem<V: UsableData, C: UsableData, P: ProblemRepr<V> = DefaultRepr<V>> {
    constraints: Vec<(Constraint<V>, C)>,
    variables: HashMap<V, Variable>,
    objective: Objective<V>,
    repr: P,
}

impl<V: UsableData + std::fmt::Display, C: UsableData + std::fmt::Display, P: ProblemRepr<V>>
    std::fmt::Display for Problem<V, C, P>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "variables:")?;
        for (i, (v, desc)) in self.variables.iter().enumerate() {
            write!(f, "{}) {}: {}", i, v, desc)?;
        }

        writeln!(f, "constraints:")?;
        for (i, (c, desc)) in self.constraints.iter().enumerate() {
            writeln!(f, "{}) {} ({})", i, c, desc)?;
        }

        write!(f, "objective: {}", self.objective)?;

        Ok(())
    }
}

impl<V: UsableData, C: UsableData, P: ProblemRepr<V>> Problem<V, C, P> {
    /// Transforms the problem back into a [ProblemBuilder].
    ///
    /// This is useful when you have a problem that works that
    /// you want to change a bit (maybe add a constraint or a variable).
    pub fn into_builder(self) -> ProblemBuilder<V, C, P> {
        ProblemBuilder {
            constraints: self.constraints,
            variables: self.variables,
            objective: self.objective,
            _phantom_data: std::marker::PhantomData,
        }
    }

    /// Creates a [ProblemBuilder] from the problem.
    ///
    /// This is useful when you have a problem that works that
    /// you want to change a bit (maybe add a constraint or a variable).
    ///
    /// This functions works like [Problem::into_builder] but does not
    /// consume the problem.
    pub fn builder(&self) -> ProblemBuilder<V, C, P> {
        ProblemBuilder {
            constraints: self.constraints.clone(),
            variables: self.variables.clone(),
            objective: self.objective.clone(),
            _phantom_data: std::marker::PhantomData,
        }
    }

    /// Returns the constraints of the problem.
    ///
    /// The constraints are returned as a list of tuples.
    /// The first element of the tuple is the algebraic constraint (described by a [linexpr::Constraint]).
    /// The second element is a description of the constraint (given at
    /// building time).
    pub fn get_constraints(&self) -> &[(Constraint<V>, C)] {
        &self.constraints[..]
    }

    /// Returns the list of variables.
    ///
    /// The result is a map associating to each variable name
    /// a description of type [Variable].
    pub fn get_variables(&self) -> &HashMap<V, Variable> {
        &self.variables
    }

    /// Returns the objective of the problem.
    ///
    /// The objective is described by a [Objective] and bundles a linear expression (of type [linexpr::LinExpr])
    /// together with an optimization direction (of type [ObjectiveSense]).
    pub fn get_objective(&self) -> &Objective<V> {
        &self.objective
    }

    /// Try to blame a partial solution
    ///
    /// A partial solution only has some variables defined and for which
    /// some values are still unknown.
    ///
    /// Even for such a partial solution, some constraints might already be known
    /// not to be satisfied (or not possibly be satisfied). The simplest case is when
    /// all the variables that appear in the constraints are defined and the constraint
    /// can simply be checked.
    ///
    /// This function checks precisely this for each constraint of the problem and returns
    /// a list of problematic constraints.
    ///
    /// The partial solution is represented by a [ConfigData]. Some variables can be
    /// undefined, that's part of the representation. Some extra variables (not defined
    /// in the problem) can also be given values, they will just be ignored.
    /// There is also no check on the values of the variables (so you can put a half-integer
    /// value on an integer variable, this won't be checked).
    ///
    /// Here is an example:
    /// ```
    /// # use collomatique_ilp::{ProblemBuilder, Variable, linexpr::LinExpr, ConfigData};
    /// let a = LinExpr::<String>::var("A");
    /// let b = LinExpr::<String>::var("B");
    /// let c = LinExpr::<String>::var("C");
    ///
    /// let constraint1 = (&a + &b).leq(&LinExpr::constant(1.));
    /// let constraint2 = (&b + &c).geq(&LinExpr::constant(2.));
    ///
    /// let problem = ProblemBuilder::<String,String>::new()
    ///     .set_variable("A", Variable::binary())
    ///     .set_variable("B", Variable::binary())
    ///     .set_variable("C", Variable::binary())
    ///     .add_constraint(constraint1, "A + B <= 1")
    ///     .add_constraint(constraint2.clone(), "B + C >= 2")
    ///     .build()
    ///     .expect("No undeclared variables");
    ///
    /// let config_data = ConfigData::<String>::new()
    ///     .set("B", 0.0);
    ///
    /// let list = problem.partial_blame(&config_data);
    ///
    /// // The second constraint cannot be satisfied because C is binary
    /// assert_eq!(list, vec![(constraint2, String::from("B + C >= 2"))]);
    /// ```
    pub fn partial_blame(&self, config_data: &ConfigData<V>) -> Vec<(Constraint<V>, C)> {
        let values = config_data.get_values();
        let mut output = vec![];

        for (constraint, desc) in &self.constraints {
            let reduced = constraint.reduce(&values);

            if !reduced.range_check(&self.variables) {
                output.push((constraint.clone(), desc.clone()));
            }
        }

        output
    }

    /// Produce a new problem keeping only some constraints, variables and
    /// objective terms.
    ///
    /// Each of the problem's three parts is filtered by its own predicate,
    /// independently and literally — **nothing is auto-pruned**:
    /// - a constraint is kept when `keep_constraint(&constraint, &desc)` is `true`;
    /// - a variable is kept when `keep_variable(&var)` is `true`;
    /// - an objective term is kept when `keep_obj_term(&var)` is `true` (dropped
    ///   terms are effectively set to zero).
    ///
    /// The result is reassembled with [`ProblemBuilder::build`], whose existing
    /// consistency check is the only guard: if a kept constraint or a kept
    /// objective term references a variable that was *not* kept, this returns
    /// [`BuildError::UndeclaredVariableInConstraint`] /
    /// [`BuildError::UndeclaredVariableInObjFunc`]. In other words, the caller
    /// is free to remove whatever they like as long as the result is
    /// consistent, and inconsistency is reported rather than silently repaired.
    pub fn filter<FC, FV, FO>(
        &self,
        mut keep_constraint: FC,
        mut keep_variable: FV,
        keep_obj_term: FO,
    ) -> BuildResult<Problem<V, C, P>, V, C>
    where
        FC: FnMut(&Constraint<V>, &C) -> bool,
        FV: FnMut(&V) -> bool,
        FO: FnMut(&V) -> bool,
    {
        let kept_constraints: Vec<(Constraint<V>, C)> = self
            .constraints
            .iter()
            .filter(|(c, desc)| keep_constraint(c, desc))
            .cloned()
            .collect();

        let variables: HashMap<V, Variable> = self
            .variables
            .iter()
            .filter(|(v, _)| keep_variable(v))
            .map(|(v, kind)| (v.clone(), kind.clone()))
            .collect();

        let objective = self.objective.retained(keep_obj_term);

        let builder: ProblemBuilder<V, C, P> = ProblemBuilder::new()
            .set_variables(variables)
            .add_constraints(kept_constraints)
            .set_objective(objective);
        builder.build()
    }

    /// Produce a new problem mapping *both* its variables and its constraint
    /// descriptions through user-provided functions, keeping the same shape.
    ///
    /// This is the constraint-desc-aware counterpart to [`Constraint::transmute`]
    /// / [`Objective::transmute`]: `var_fn` renames every variable (in the
    /// variable set, the constraints and the objective) and `desc_fn` rewrites
    /// every constraint description. It is the shared primitive behind the
    /// "rebuild a problem in a wrapped variable/description space" pattern used
    /// by the incremental and closest-solution strategies.
    ///
    /// The result is reassembled with [`ProblemBuilder::build`]; because
    /// `var_fn` need not be injective, colliding renames are reported as a
    /// [`BuildError`] rather than silently merged (same contract as [`filter`]).
    ///
    /// [`filter`]: Problem::filter
    pub fn transmute<V2, C2, FV, FC>(
        &self,
        mut var_fn: FV,
        mut desc_fn: FC,
    ) -> BuildResult<Problem<V2, C2>, V2, C2>
    where
        V2: UsableData,
        C2: UsableData,
        FV: FnMut(&V) -> V2,
        FC: FnMut(&C) -> C2,
    {
        let variables: HashMap<V2, Variable> = self
            .variables
            .iter()
            .map(|(v, kind)| (var_fn(v), kind.clone()))
            .collect();

        let constraints: Vec<(Constraint<V2>, C2)> = self
            .constraints
            .iter()
            .map(|(c, desc)| (c.transmute(&mut var_fn), desc_fn(desc)))
            .collect();

        let objective = self.objective.transmute(&mut var_fn);

        ProblemBuilder::new()
            .set_variables(variables)
            .add_constraints(constraints)
            .set_objective(objective)
            .build()
    }
}

/// Report on confirmity between configuration data and an ILP problem
///
/// The structure [ConfigData] can represent the data for a configuration.
/// But it might not correspond to a given [Problem] for 3 major reasons:
/// - some variables (for the problem) might not have an associated value in the configuration
/// - some variables in the configuration are not part of the problem
/// - some variables, though part of the problem, do not conform to their type.
///
/// This report stores these problematic variables either as a result from a call
/// to [Problem::check_config_data_variables] or as an error when calling
/// [Problem::build_config].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigDataVarCheck<V: UsableData> {
    /// Set of missing variables in the configuration data (with respect to the given problem)
    pub missing_variables: HashSet<V>,
    /// Set of excess variables in the configuration data (variables not present in the given problem)
    pub excess_variables: HashSet<V>,
    /// Set of non-conforming variables in the configuration data
    /// (variables with values not conforming to their type with respect to the given problem)
    pub non_conforming_variables: HashSet<V>,
}

impl<V: UsableData> ConfigDataVarCheck<V> {
    /// Returns true if the report is empty, that is if there is no issue between
    /// the configuration data and the given problem.
    pub fn is_empty(&self) -> bool {
        self.missing_variables.is_empty()
            && self.excess_variables.is_empty()
            && self.non_conforming_variables.is_empty()
    }
}

impl<V: UsableData, C: UsableData, P: ProblemRepr<V>> Problem<V, C, P> {
    /// Checks if there are mismatches between the variables in a configuration data
    /// (represented by a [ConfigData]) and the variables in the problem.
    ///
    /// The structure [ConfigData] can represent the data for a configuration.
    /// But it might not correspond to a given [Problem] for 2 major reasons:
    /// - some variables (for the problem) might not have an associated value in the configuration
    /// - some variables in the configuration are not part of the problem
    ///
    /// This functions checks for this and returns a report (possibly empty - see [ConfigDataVarCheck::is_empty])
    /// in a structure of type [ConfigDataVarCheck].
    pub fn check_config_data_variables(
        &self,
        config_data: &ConfigData<V>,
    ) -> ConfigDataVarCheck<V> {
        let config_vars: HashSet<V> = config_data.values.keys().cloned().collect();
        let problem_vars: HashSet<V> = self.variables.keys().cloned().collect();

        let vars_in_common = config_vars.intersection(&problem_vars);

        ConfigDataVarCheck {
            missing_variables: problem_vars.difference(&config_vars).cloned().collect(),
            excess_variables: config_vars.difference(&problem_vars).cloned().collect(),
            non_conforming_variables: vars_in_common
                .filter(|&x| !self.check_variable_conformity(config_data, x))
                .cloned()
                .collect(),
        }
    }

    /// Internal helper function: checks that a variable of a [ConfigData] is conforming
    /// with respect to the current [Problem].
    ///
    /// A variable is conforming if it is indeed part of the problem
    /// and if its value conforms to its type (as given by the problem).
    fn check_variable_conformity(&self, config_data: &ConfigData<V>, name: &V) -> bool {
        let Some(value) = config_data.values.get(name).map(|x| x.into_inner()) else {
            return false;
        };

        self.check_value_conformity(name, value)
    }

    /// Internal helper function: checks that a value for a variable is conforming
    /// with respect to the current [Problem].
    ///
    /// A variable is conforming if it is indeed part of the problem
    /// and if its value conforms to its type (as given by the problem).
    fn check_value_conformity(&self, name: &V, value: f64) -> bool {
        let Some(var_constraint) = self.variables.get(name) else {
            return false;
        };

        if !var_constraint.checks_value(value) {
            return false;
        }

        true
    }

    /// Builds a [Config] for the problem from a [ConfigData] without checking first
    /// if the variables match.
    ///
    /// # Safety
    ///
    /// This is obviously unsafe. Unless you are sure that the [ConfigData] does indeed
    /// have the right variables, you should first check with [Problem::check_config_data_variables]
    /// or rather call [Problem::build_config] which will have a sanity check first.
    pub unsafe fn build_config_unchecked(&self, config_data: ConfigData<V>) -> Config<'_, V, C, P> {
        let repr = self.repr.config_from(&config_data.values);

        Config {
            problem: self,
            values: config_data.values,
            repr,
        }
    }

    /// Builds a [Config] for the problem from a [ConfigData].
    ///
    /// This functions does the necessary sanity checks first. If some variables are
    /// missing (or in excess) in the configuration data, the function will fail and
    /// return a report in a [ConfigDataVarCheck].
    ///
    /// Otherwise, this will return a [Config] suited for the current problem.
    pub fn build_config(
        &self,
        config_data: ConfigData<V>,
    ) -> Result<Config<'_, V, C, P>, ConfigDataVarCheck<V>> {
        let report = self.check_config_data_variables(&config_data);

        if !report.is_empty() {
            return Err(report);
        }

        Ok(unsafe { self.build_config_unchecked(config_data) })
    }
}

/// ILP configuration data
///
/// This data structure is an intermediary structure
/// representing an association bewteen variables
/// and their values.
///
/// The main difference with [Config] is that [ConfigData]
/// exists on its own and does not need a corresponding [Problem].
///
/// This means two things:
/// - first, it can be built easily incrementaly. You can
///   modify the values of the variables with its various methods.
/// - second, it is not, in a absolute sense, feasible or not feasible.
///   A configuration is feasible if it satisfies all the hard
///   constraints of a problem. This of course depends on the problem
///   and assumes *some* compatibility between the problem and the configuration.
///
/// These two points imply that [ConfigData] can act as a builder type for [Config].
/// You build a configuration from scratch and once all the variables are correctly set,
/// you can convert it to a [Config] for a specific [Problem] using [Problem::build_config].

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigData<V: UsableData> {
    values: HashMap<V, ordered_float::OrderedFloat<f64>>,
}

impl<V: UsableData> Default for ConfigData<V> {
    fn default() -> Self {
        ConfigData {
            values: HashMap::default(),
        }
    }
}

impl<V: UsableData, U: Into<V>, W: Into<f64>, T: IntoIterator<Item = (U, W)>> From<T>
    for ConfigData<V>
{
    fn from(value: T) -> Self {
        ConfigData {
            values: HashMap::from_iter(
                value
                    .into_iter()
                    .map(|(x, y)| (x.into(), ordered_float::OrderedFloat(y.into()))),
            ),
        }
    }
}

impl<V: UsableData> ConfigData<V> {
    /// Creates an empty [ConfigData] with (initially) no variables at all
    pub fn new() -> Self {
        ConfigData::default()
    }

    /// Sets a variable in the configuration to a specific value.
    ///
    /// If the variable does not exist in the configuration yet, it is
    /// simply added.
    /// If the variable already exists, it is overwritten.
    ///
    /// A variable can be removed using [ConfigData::remove].
    pub fn set<U: Into<V>, W: Into<f64>>(mut self, name: U, value: W) -> Self {
        self.values
            .insert(name.into(), ordered_float::OrderedFloat(value.into()));
        self
    }

    /// Sets multiple variables in the configuration to specific values.
    ///
    /// This works like [ConfigData::set] but allows the setting of multiple
    /// variables at a time.
    ///
    /// It takes as a parameter an iterator over tuples, containing variable names
    /// and their associated values.
    ///
    /// If a variable does not exist in the configuration yet, it is
    /// simply added.
    /// If a variable already exists, it is overwritten.
    ///
    /// If a variable appears multiple time in the iterator, each new value overwrites
    /// the previous one.
    pub fn set_iter<U: Into<V>, W: Into<f64>, T: IntoIterator<Item = (U, W)>>(
        mut self,
        values: T,
    ) -> Self {
        for (name, value) in values {
            self.values
                .insert(name.into(), ordered_float::OrderedFloat(value.into()));
        }
        self
    }

    /// Removes a variable from the configuration.
    ///
    /// If the variable is not in the configuration yet, this is
    /// simply a no-op.
    ///
    /// You can add back a variable with [ConfigData::set].
    pub fn remove<U: Into<V>>(mut self, name: U) -> Self {
        self.values.remove(&name.into());
        self
    }

    /// Removes multiple variables from the configuration.
    ///
    /// This works like [ConfigData::remove] but is designed to remove
    /// multiple variables at a time.
    ///
    /// If a variable is not in the configuration yet, it is simply ignored.
    ///
    /// If a variable appears multiple times in the iterator, this removes it
    /// only once.
    pub fn remove_iter<U: Into<V>, T: IntoIterator<Item = U>>(mut self, names: T) -> Self {
        for name in names {
            self.values.remove(&name.into());
        }
        self
    }

    /// Keeps variables based on a predicate.
    ///
    /// This function works similarly to [ConfigData::remove] and
    /// [ConfigData::remove_iter]. Its net effect is to remove variables
    /// from the configuration.
    ///
    /// It takes a closure as a parameter. It is called on each variable
    /// with its name and its value. If it returns `true`, the variable is kept.
    /// If is returns `false`, the variable is removed.
    ///
    /// This allows to remove variables based on their values rather than just their name.
    pub fn retain<F>(mut self, mut f: F) -> Self
    where
        F: FnMut(&V, f64) -> bool,
    {
        self.values.retain(|k, v| f(k, v.into_inner()));
        self
    }

    /// Returns the variables in the configuration
    ///
    /// This returns an iterator on the variables in the configuration.
    /// Only the names are given.
    ///
    /// If you also want the values, you should use [ConfigData::get_values].
    pub fn get_variables(&self) -> impl Iterator<Item = &V> {
        self.values.keys()
    }

    /// Returns the variables and their values in the configuration
    ///
    /// This returns a map associating each name to a value.
    ///
    /// If you only want the variable names, you should use [ConfigData::get_variables].
    pub fn get_values(&self) -> HashMap<V, f64> {
        self.values
            .iter()
            .map(|(x, y)| (x.clone(), y.into_inner()))
            .collect()
    }

    /// Returns the value of a single variable in the configuration
    ///
    /// This function returns the value of the variable `name`. If there
    /// is no such variable in the configuration, this returns `None`.
    ///
    /// If you want all the values of all the variables, you should use [ConfigData::get_values].
    /// If you want the list of possible variable names, you should use [ConfigData::get_variables].
    pub fn get<U: Into<V>>(&self, name: U) -> Option<f64> {
        self.values.get(&name.into()).map(|x| x.into_inner())
    }

    /// Transmutes variables
    ///
    /// Similarly to [linexpr::LinExpr::transmute] and [linexpr::Constraint::transmute]
    /// this functions produces a new [ConfigData] containing exactly the same data
    /// but using a larger set of variables.
    ///
    /// For instance:
    /// ```
    /// # use collomatique_ilp::ConfigData;
    /// // We write some expression using variables from type V1
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq)]
    /// enum V1 {
    ///     A,
    ///     B,
    ///     C,
    /// }
    ///
    /// let config_data = ConfigData::new()
    ///     .set(V1::A, 1.0)
    ///     .set(V1::B, 0.0)
    ///     .set(V1::C, 0.5);
    ///
    /// // We do something more complex that has more variables
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
    /// enum V2 {
    ///     A,
    ///     B,
    ///     C,
    ///     D,
    ///     E,
    ///     F,
    /// }
    ///
    /// // We can "transmute" the old expression into the more complex setting
    /// let config_data_transmute = config_data.transmute(|v| match v {
    ///     V1::A => V2::A,
    ///     V1::B => V2::B,
    ///     V1::C => V2::C,
    /// });
    ///
    /// let expected_result = ConfigData::new()
    ///     .set(V2::A, 1.0)
    ///     .set(V2::B, 0.0)
    ///     .set(V2::C, 0.5);
    /// assert_eq!(config_data_transmute, expected_result);
    /// ```
    pub fn transmute<U: UsableData, F: FnMut(&V) -> U>(&self, mut f: F) -> ConfigData<U> {
        self.try_transmute(|x| Some(f(x)))
            .expect("None should never be returned")
    }

    /// Transmutes variables
    ///
    /// Works like [Self::transmute] but consumes the ConfigData
    ///
    /// For instance:
    /// ```
    /// # use collomatique_ilp::ConfigData;
    /// // We write some expression using variables from type V1
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
    /// enum V1 {
    ///     A,
    ///     B,
    ///     C,
    /// }
    ///
    /// let config_data = ConfigData::new()
    ///     .set(V1::A, 1.0)
    ///     .set(V1::B, 0.0)
    ///     .set(V1::C, 0.5);
    ///
    /// // We do something more complex that has more variables
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
    /// enum V2 {
    ///     A,
    ///     B,
    ///     C,
    ///     D,
    ///     E,
    ///     F,
    /// }
    ///
    /// // We can "transmute" the old expression into the more complex setting
    /// let config_data_transmute = config_data.into_transmuted(|v| match v {
    ///     V1::A => V2::A,
    ///     V1::B => V2::B,
    ///     V1::C => V2::C,
    /// });
    ///
    /// let expected_result = ConfigData::new()
    ///     .set(V2::A, 1.0)
    ///     .set(V2::B, 0.0)
    ///     .set(V2::C, 0.5);
    /// assert_eq!(config_data_transmute, expected_result);
    /// ```
    pub fn into_transmuted<U: UsableData, F: FnMut(V) -> U>(self, mut f: F) -> ConfigData<U> {
        let mut new_values = HashMap::new();

        for (var, value) in self.values {
            new_values.insert(f(var), value);
        }

        ConfigData { values: new_values }
    }

    /// Transmutes variables
    ///
    /// Similarly to [linexpr::LinExpr::try_transmute] and [linexpr::Constraint::try_transmute]
    /// this functions produces a new [ConfigData] containing exactly the same data
    /// but using a larger set of variables.
    /// It works basically as [ConfigData::transmute] but is a faillible version thereof.
    ///
    /// For instance, this works without failure:
    /// ```
    /// # use collomatique_ilp::ConfigData;
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
    /// enum V1 {
    ///     A,
    ///     B,
    ///     C,
    /// }
    ///
    /// let config_data = ConfigData::new()
    ///     .set(V1::A, 1.0)
    ///     .set(V1::B, 0.0)
    ///     .set(V1::C, 0.5);
    ///
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
    /// enum V2 {
    ///     A,
    ///     B,
    ///     C,
    ///     D,
    ///     E,
    ///     F,
    /// }
    ///
    /// let config_data_transmute = config_data.try_transmute(|v| match v {
    ///     V1::A => Some(V2::A),
    ///     V1::B => Some(V2::B),
    ///     V1::C => Some(V2::C),
    /// }).unwrap(); // This should not fail
    ///
    /// let expected_result = ConfigData::new()
    ///     .set(V2::A, 1.0)
    ///     .set(V2::B, 0.0)
    ///     .set(V2::C, 0.5);
    /// assert_eq!(config_data_transmute, expected_result);
    /// ```
    /// But this fails because of the C variable:
    /// ```
    /// # use collomatique_ilp::ConfigData;
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
    /// enum V1 {
    ///     A,
    ///     B,
    ///     C,
    /// }
    ///
    /// let config_data = ConfigData::new()
    ///     .set(V1::A, 1.0)
    ///     .set(V1::B, 0.0)
    ///     .set(V1::C, 0.5);
    ///
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
    /// enum V3 {
    ///     A,
    ///     B,
    ///     D,
    ///     E,
    ///     F,
    /// }
    ///
    /// let config_data_transmute = config_data.try_transmute(|v| match v {
    ///     V1::A => Some(V3::A),
    ///     V1::B => Some(V3::B),
    ///     V1::C => None,
    /// });
    ///
    /// assert_eq!(config_data_transmute, None);
    /// ```
    pub fn try_transmute<U: UsableData, F: FnMut(&V) -> Option<U>>(
        &self,
        mut f: F,
    ) -> Option<ConfigData<U>> {
        let mut new_values = HashMap::new();

        for (var, value) in &self.values {
            new_values.insert(f(var)?, *value);
        }

        Some(ConfigData { values: new_values })
    }

    /// Transmutes and filters variables at once
    ///
    /// Works like [ConfigData::transmute], but the closure returns an `Option`: a variable
    /// for which it returns `Some(new_name)` is renamed and kept, and a variable for which
    /// it returns `None` is dropped. Unlike [ConfigData::try_transmute], a `None` does not
    /// abort the whole operation — it removes just that one variable.
    ///
    /// For instance:
    /// ```
    /// # use collomatique_ilp::ConfigData;
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
    /// enum V1 {
    ///     A,
    ///     B,
    ///     C,
    /// }
    ///
    /// let config_data = ConfigData::new()
    ///     .set(V1::A, 1.0)
    ///     .set(V1::B, 0.0)
    ///     .set(V1::C, 0.5);
    ///
    /// #[derive(Clone, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
    /// enum V2 {
    ///     A,
    ///     B,
    ///     D,
    ///     E,
    ///     F,
    /// }
    ///
    /// // A and B are kept (and renamed), C is dropped
    /// let config_data_filtered = config_data.filter_transmute(|v| match v {
    ///     V1::A => Some(V2::A),
    ///     V1::B => Some(V2::B),
    ///     V1::C => None,
    /// });
    ///
    /// let expected_result = ConfigData::new()
    ///     .set(V2::A, 1.0)
    ///     .set(V2::B, 0.0);
    /// assert_eq!(config_data_filtered, expected_result);
    /// ```
    pub fn filter_transmute<U: UsableData, F: FnMut(&V) -> Option<U>>(
        &self,
        mut f: F,
    ) -> ConfigData<U> {
        let mut new_values = HashMap::new();

        for (var, value) in &self.values {
            if let Some(new_var) = f(var) {
                new_values.insert(new_var, *value);
            }
        }

        ConfigData { values: new_values }
    }
}

/// A configuration for a [Problem].
///
/// A configuration is the affectation of a value to every variable of a
/// problem. As such, a [Config] is specific to a [Problem].
///
/// Such a configuration does not need to be *feasible* (meaning that
/// it does not have to satisfy the various inequalities and so it does
/// not have to be a solution of the problem). But it does need
/// to be a valid configuration, which means that all the variables
/// and only the variables of the problem have a value attributed to them
/// and these values conform to their prescribed type.
///
/// We do not require though that the variable ranges are satisfied. This
/// is considered to be a inequality on the variable and as such a constraint
/// that does not need to be satisfied.
///
/// [Config] represents such a valid configuration. It is usually built
/// from a [ConfigData] that has been checked and transformed using [Problem::build_config].
///
/// A [Config], because it is linked to a problem, keeps a reference to its
/// problem which explains the needed lifetime `'a`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> {
    problem: &'a Problem<V, C, P>,
    values: HashMap<V, ordered_float::OrderedFloat<f64>>,
    repr: P::Config<'a>,
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> Config<'a, V, C, P> {
    /// Returns the [Problem] this [Config] is associated to.
    pub fn get_problem(&self) -> &Problem<V, C, P> {
        self.problem
    }

    /// Returns the variables in the configuration
    ///
    /// This returns an iterator on the variables in the configuration.
    /// Only the names are given.
    ///
    /// If you also want the values, you should use [Config::get_values].
    pub fn get_variables(&self) -> impl Iterator<Item = &V> {
        self.values.keys()
    }

    /// Returns the variables and their values in the configuration
    ///
    /// This returns a map associating each name to a value.
    ///
    /// If you only want the variable names, you should use [Config::get_variables].
    pub fn get_values(&self) -> HashMap<V, f64> {
        self.values
            .iter()
            .map(|(x, y)| (x.clone(), y.into_inner()))
            .collect()
    }

    /// Returns the value of the variable `name`.
    ///
    /// If the variable is not part of the [Problem] (and thus
    /// not part of [Config]), this function returns `None`.
    pub fn get<T: Into<V>>(&self, name: T) -> Option<f64> {
        self.values.get(&name.into()).map(|x| x.into_inner())
    }

    /// Returns the value of objective function for this configuration.
    ///
    /// Though it has less of a purpose in this case, this is also
    /// defined for non-feasible configuration.
    pub fn eval(&self) -> f64 {
        let value_map: HashMap<V, f64> = self
            .values
            .iter()
            .map(|(x, y)| (x.clone(), y.into_inner()))
            .collect();
        self.problem
            .objective
            .get_function()
            .eval(&value_map)
            .expect("There should be no variable missing")
    }

    /// Returns true if the configuration is feasible
    pub fn is_feasible(&self) -> bool {
        for (var, value) in &self.values {
            let desc = &self.problem.variables[var];
            let v = value.into_inner();

            if let Some(m) = desc.get_min()
                && f64_lt(v, m)
            {
                return false;
            }
            if let Some(m) = desc.get_max()
                && f64_gt(v, m)
            {
                return false;
            }
        }

        self.repr.is_feasible()
    }

    /// Blames unsatisfied constraints
    ///
    /// This returns an iterator of the unsatisfied constraints.
    /// The iterator iterates over tuples containing
    /// the actual problematic constraints and the corresponding descriptions
    /// that was provided at problem construction.
    ///
    /// It can be empty if all the constraints are satisfied.
    pub fn blame(&self) -> impl ExactSizeIterator<Item = &(Constraint<V>, C)> {
        let unsatisfied_constraints = self.repr.unsatisfied_constraints();

        unsatisfied_constraints
            .into_iter()
            .map(|i| &self.problem.constraints[i])
    }

    /// Turns a configuration into a feasible configuration
    ///
    /// If the configuration is feasible, it is turned into a [FeasibleConfig].
    /// Otherwise, this returns `None`.
    pub fn into_feasible(self) -> Option<FeasibleConfig<'a, V, C, P>> {
        if !self.is_feasible() {
            return None;
        }

        Some(unsafe { self.into_feasible_unchecked() })
    }

    /// Turns a configuration into a feasible configuration
    ///
    /// # Safety
    ///
    /// This is the unchecked (and therefore unsafe) version of [Config::into_feasible].
    pub unsafe fn into_feasible_unchecked(self) -> FeasibleConfig<'a, V, C, P> {
        FeasibleConfig(self)
    }
}

impl<'a, V: UsableData + std::fmt::Display, C: UsableData + std::fmt::Display, P: ProblemRepr<V>>
    std::fmt::Display for Config<'a, V, C, P>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, (v, desc)) in self.values.iter().enumerate() {
            write!(f, "{}) {}: {}", i, v, desc)?;
        }

        Ok(())
    }
}

/// A feasible configuration
///
/// A feasible configuration is a configuration that satisfies all
/// the *hard* constraints (all the inequalities and equalities).
///
/// This type represents a configuration that is known to be feasible.
/// It is constructed by [Config::into_feasible].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeasibleConfig<'a, V: UsableData, C: UsableData, P: ProblemRepr<V> = DefaultRepr<V>>(
    Config<'a, V, C, P>,
);

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> FeasibleConfig<'a, V, C, P> {
    /// Turns a [FeasibleConfig] back into a [Config].
    pub fn into_inner(self) -> Config<'a, V, C, P> {
        self.0
    }

    /// Gives a reference to the inner [Config].
    ///
    /// This is normally not needed as [FeasibleConfig]
    /// implements [std::ops::Deref].
    pub fn inner(&self) -> &Config<'a, V, C, P> {
        &self.0
    }
}

impl<'a, V: UsableData, C: UsableData, P: ProblemRepr<V>> std::ops::Deref
    for FeasibleConfig<'a, V, C, P>
{
    type Target = Config<'a, V, C, P>;

    fn deref(&self) -> &Self::Target {
        self.inner()
    }
}

impl<'a, V: UsableData + std::fmt::Display, C: UsableData + std::fmt::Display, P: ProblemRepr<V>>
    std::fmt::Display for FeasibleConfig<'a, V, C, P>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.inner().fmt(f)
    }
}
