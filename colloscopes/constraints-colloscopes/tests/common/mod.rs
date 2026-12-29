use std::collections::{BTreeMap, HashSet};

use collomatique_constraints_colloscopes::{
    BuildMode, ColloscopeIrModel, IlpConstraintSource, IlpVar, IrModel, MinimalBlame, Var,
    ViolationImplication, build_ir, lower_to_ilp_problem, specialize_for_fixed_group_lists,
};
use collomatique_ilp::solvers::collo_highs::ColloHighsSolver;
use collomatique_ilp::solvers::{CallbackSolverModel, ProgressIncumbentInfo, Solver};
use collomatique_ilp::{ConfigData, LinExpr, Problem, ProblemBuilder, UsableData};
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::ids::{GroupListId, StudentId};

#[allow(dead_code)]
pub type IrIlpProblem<E, C> = Problem<IlpVar<Var, E>, IlpConstraintSource<E, C>>;

/// Build the full IR model for `params`, specializing away fixed group lists when non-empty.
#[allow(dead_code)]
pub fn build_specialized_ir(
    params: &Parameters,
    fixed_group_lists: &BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
) -> ColloscopeIrModel {
    let ir = build_ir(params, BuildMode::Full);
    if fixed_group_lists.is_empty() {
        ir
    } else {
        specialize_for_fixed_group_lists(&ir, params, fixed_group_lists)
    }
}

/// Differential ILP checker oracle operating on a pre-lowered **objective-free**
/// ILP problem (`lower_to_ilp_problem(&ir.without_objectives())`).
///
/// Reconstructs all extra/helper variables from `base_config` via a pure-feasibility
/// HiGHS problem containing only `DefiningExtra` constraints and base variable pins
/// (zero `User` constraints, zero objective), then evaluates every `User` constraint
/// in `checker_pb` and returns both the full violated set and the [`MinimalBlame`].
#[allow(dead_code)]
pub fn ilp_check_all_and_minimal_blame_from_problem<E, C>(
    checker_pb: &IrIlpProblem<E, C>,
    base_config: &ConfigData<Var>,
) -> (HashSet<C>, MinimalBlame<C>)
where
    E: UsableData,
    C: UsableData + ViolationImplication,
{
    let full_config_data = if checker_pb.get_variables().is_empty() {
        ConfigData::new()
    } else {
        let mut builder = ProblemBuilder::<IlpVar<Var, E>, ()>::new().set_variables(
            checker_pb
                .get_variables()
                .iter()
                .map(|(v, d)| (v.clone(), d.clone())),
        );
        for (constraint, source) in checker_pb.get_constraints() {
            if matches!(source, IlpConstraintSource::DefiningExtra { .. }) {
                builder = builder.add_constraint(constraint.clone(), ());
            }
        }
        for var in checker_pb.get_variables().keys() {
            if let IlpVar::Base(base_var) = var {
                let val = base_config.get(base_var.clone()).unwrap_or_else(|| {
                    panic!("missing base variable {base_var:?} in base ConfigData")
                });
                builder = builder
                    .add_constraint(LinExpr::var(var.clone()).eq(&LinExpr::constant(val)), ());
            }
        }
        let recon_pb = builder
            .build()
            .expect("ILP checker reconstruction problem should build");
        let solver = ColloHighsSolver::new();
        let recon_sol = solver
            .build_model(&recon_pb)
            .solve_with_callback(|progress| progress.incumbent_info().is_none())
            .config
            .expect("ILP checker extra reconstruction should succeed");
        ConfigData::from(recon_sol.get_values())
    };

    let checked = checker_pb
        .build_config(full_config_data)
        .expect("reconstructed config should conform to checker problem");

    let mut all_violated = HashSet::new();
    let mut minimal = MinimalBlame::new();
    for (_constraint, source) in checked.blame() {
        match source {
            IlpConstraintSource::User { desc, .. } => {
                all_violated.insert(desc.clone());
                minimal.push(desc.clone());
            }
            IlpConstraintSource::DefiningExtra { extra, index } => {
                panic!(
                    "reconstructed solution violated DefiningExtra constraint {extra:?}#{index}"
                );
            }
        }
    }
    (all_violated, minimal)
}

/// Lower `&ir.without_objectives()` to an ILP checker problem and evaluate `base_config`.
#[allow(dead_code)]
pub fn ilp_check_all_and_minimal_blame_from_ir<E, C, O>(
    ir: &IrModel<Var, E, C, O>,
    base_config: &ConfigData<Var>,
) -> (HashSet<C>, MinimalBlame<C>)
where
    E: UsableData,
    C: UsableData + ViolationImplication,
{
    let checker_pb = lower_to_ilp_problem(&ir.without_objectives())
        .expect("checker ILP lowering should succeed");
    ilp_check_all_and_minimal_blame_from_problem(&checker_pb, base_config)
}

/// Convenience wrapper returning only the [`MinimalBlame`] from a pre-lowered checker problem.
#[allow(dead_code)]
pub fn ilp_check_blame_from_problem<E, C>(
    checker_pb: &IrIlpProblem<E, C>,
    base_config: &ConfigData<Var>,
) -> MinimalBlame<C>
where
    E: UsableData,
    C: UsableData + ViolationImplication,
{
    ilp_check_all_and_minimal_blame_from_problem(checker_pb, base_config).1
}

/// Convenience wrapper returning only the [`MinimalBlame`] from an [`IrModel`].
#[allow(dead_code)]
pub fn ilp_check_blame_from_ir<E, C, O>(
    ir: &IrModel<Var, E, C, O>,
    base_config: &ConfigData<Var>,
) -> MinimalBlame<C>
where
    E: UsableData,
    C: UsableData + ViolationImplication,
{
    ilp_check_all_and_minimal_blame_from_ir(ir, base_config).1
}
