use crate::extras::{
    MyBundle, V, base_var, extra_var, students_for_subject_period_group_list,
    subject_interrogation_params,
};
use crate::ids::GroupNum;
use crate::types::{ExtraVarName, ProgressiveConstraint, QualityConstraint};
use crate::vars::{Var, VarEnv};
use collomatique_ilp::int_linexpr::{IntConstraint, IntLinExpr};

pub(super) fn build(env: &VarEnv) -> MyBundle {
    let mut bundle = MyBundle::new();
    for ((period, subject), &group_list) in env.group_lists.subjects_associations.iter() {
        let Some(interrog_params) = subject_interrogation_params(env, subject) else {
            continue;
        };
        let min_students = interrog_params.students_per_group.start().get();
        let max_students = interrog_params.students_per_group.end().get();

        if !env.group_lists.group_list_map.contains(&group_list) {
            continue;
        }

        for group in GroupNum::enumerate(env, group_list) {
            bundle = add_reification(env, bundle, group_list, group, subject, period);

            if env.is_group_list_fixed(group_list) {
                continue;
            }

            let students = students_for_subject_period_group_list(env, group_list, subject, period);

            let count: IntLinExpr<V> = students
                .iter()
                .map(|&student| {
                    IntLinExpr::var(base_var(Var::StudentInGroup {
                        student,
                        group_list,
                        group,
                    }))
                })
                .sum();

            let group_has = IntLinExpr::var(extra_var(ExtraVarName::GroupHasStudentsForSubject {
                group_list,
                group,
                subject,
                period,
            }));
            let min_constraint = count.clone().geq(&(i64::from(min_students) * group_has));
            bundle = bundle.with_constraint(
                min_constraint,
                ProgressiveConstraint::StudentsPerGroupForSubjectMin {
                    group_list,
                    group,
                    subject,
                    period,
                    min_students,
                }
                .into(),
            );

            let max_constraint = count.leq(&IntLinExpr::constant(i64::from(max_students)));
            bundle = bundle.with_constraint(
                max_constraint,
                QualityConstraint::StudentsPerGroupForSubjectMax {
                    group_list,
                    group,
                    subject,
                    period,
                    max_students,
                }
                .into(),
            );
        }
    }
    bundle
}

fn add_reification(
    env: &VarEnv,
    bundle: MyBundle,
    group_list: collomatique_state_colloscopes::ids::GroupListId,
    group: GroupNum,
    subject: collomatique_state_colloscopes::ids::SubjectId,
    period: collomatique_state_colloscopes::ids::PeriodId,
) -> MyBundle {
    let var = ExtraVarName::GroupHasStudentsForSubject {
        group_list,
        group,
        subject,
        period,
    };

    if env.is_group_list_fixed(group_list) {
        let enrolled = env.assignments.students(period, subject);
        let has_students = env.fixed_group_has_enrolled(group_list, group.index(), enrolled);
        if has_students {
            bundle
                .and_reified(var, move || {
                    vec![IntLinExpr::constant(0).leq(&IntLinExpr::constant(0))]
                })
                .expect("no duplicate extras")
        } else {
            bundle
                .and_reified(var, move || vec![IntConstraint::infeasible()])
                .expect("no duplicate extras")
        }
    } else {
        let students = students_for_subject_period_group_list(env, group_list, subject, period);
        bundle
            .and_reified(var, move || {
                let sum: IntLinExpr<V> = students
                    .iter()
                    .map(|&student| {
                        IntLinExpr::var(base_var(Var::StudentInGroup {
                            student,
                            group_list,
                            group,
                        }))
                    })
                    .sum();
                vec![sum.geq(&IntLinExpr::constant(1))]
            })
            .expect("no duplicate extras")
    }
}
