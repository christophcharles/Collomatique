use crate::extras::{MyBundle, V, extra_var, weeks_for_week_pattern};
use crate::ids::SlotId;
use crate::types::{ExtraVarName, StructuralConstraint};
use crate::vars::{Var, VarEnv};
use collomatique_ilp::Variable;
use collomatique_ilp::int_linexpr::IntLinExpr;
use collomatique_ilp::linexpr::LinExpr;
use collomatique_ilp_modeler::{ExtraEntry, ExtraVar};
use collomatique_state_colloscopes::IncompatLevel;
use std::collections::BTreeSet;

pub(super) fn build(env: &VarEnv) -> MyBundle {
    let mut bundle = MyBundle::new();
    let mut soft_expr: LinExpr<V> = LinExpr::constant(0.0);
    let mut has_soft_terms = false;

    let all_interrog_slots = env.all_interrog_slots();

    for (incompat_id, incompat) in env.incompats.incompat_map.iter() {
        let Some(subject) = env.subjects.find_subject(incompat.subject_id) else {
            continue;
        };

        let incompat_weeks =
            weeks_for_week_pattern(env, incompat.week_pattern_id, &subject.excluded_periods);
        let num_incompat_slots = incompat.slots.len();
        let minimum_free_slots = incompat.minimum_free_slots.get() as usize;

        for &(week, period_id, week_id) in &incompat_weeks {
            let enrolled_in_subject = env.assignments.students(period_id, incompat.subject_id);
            let Some(enrolled_students) = enrolled_in_subject else {
                continue;
            };

            for &student in enrolled_students {
                let level = env
                    .incompats
                    .level_for(period_id, student, incompat_id)
                    .expect("incompat_id comes from incompat_map");

                match level {
                    IncompatLevel::NotEnforced => continue,
                    IncompatLevel::Hard => {
                        if num_incompat_slots == minimum_free_slots {
                            for incompat_swd in &incompat.slots {
                                let overlapping = env.overlapping_interrog_slots(
                                    &all_interrog_slots,
                                    incompat_swd,
                                    student,
                                    week_id,
                                );
                                for slot in overlapping {
                                    let expr = IntLinExpr::<V>::var(extra_var(
                                        ExtraVarName::StudentAtInterrogation {
                                            student,
                                            slot,
                                            week,
                                        },
                                    ));
                                    bundle = bundle.with_constraint(
                                        expr.leq(&IntLinExpr::constant(0)),
                                        StructuralConstraint::IncompatSaturated {
                                            student,
                                            incompat: incompat_id,
                                            subject: incompat.subject_id,
                                            week,
                                        }
                                        .into(),
                                    );
                                }
                            }
                        } else {
                            let sum: IntLinExpr<V> = (0..num_incompat_slots)
                                .map(|idx| {
                                    IntLinExpr::var(extra_var(
                                        ExtraVarName::StudentNotAtIncompatSlot {
                                            student,
                                            incompat: incompat_id,
                                            incompat_slot_index: idx,
                                            week,
                                        },
                                    ))
                                })
                                .sum();
                            bundle = bundle.with_constraint(
                                sum.geq(&IntLinExpr::constant(minimum_free_slots as i64)),
                                StructuralConstraint::IncompatNonSaturated {
                                    student,
                                    incompat: incompat_id,
                                    subject: incompat.subject_id,
                                    week,
                                    minimum_free_slots: incompat.minimum_free_slots.get(),
                                }
                                .into(),
                            );
                        }
                    }
                    IncompatLevel::Soft => {
                        if num_incompat_slots == minimum_free_slots {
                            let mut overlapping_slots: BTreeSet<SlotId> = BTreeSet::new();
                            for incompat_swd in &incompat.slots {
                                overlapping_slots.extend(env.overlapping_interrog_slots(
                                    &all_interrog_slots,
                                    incompat_swd,
                                    student,
                                    week_id,
                                ));
                            }
                            for slot in overlapping_slots {
                                soft_expr += crate::weights::BASE
                                    * LinExpr::var(extra_var(
                                        ExtraVarName::StudentAtInterrogation {
                                            student,
                                            slot,
                                            week,
                                        },
                                    ));
                                has_soft_terms = true;
                            }
                        } else {
                            let excess_var = ExtraVarName::IncompatExcess {
                                student,
                                incompat: incompat_id,
                                week,
                            };
                            bundle = bundle
                                .with_extra(
                                    excess_var.clone(),
                                    ExtraEntry::new(
                                        Variable::uinteger().max(minimum_free_slots as f64),
                                        move |_factory, _ctx, e| {
                                            let mut lhs: LinExpr<ExtraVar<Var, ExtraVarName>> =
                                                LinExpr::var(ExtraVar::Extra(e));
                                            for idx in 0..num_incompat_slots {
                                                lhs += LinExpr::var(ExtraVar::Extra(
                                                    ExtraVarName::StudentNotAtIncompatSlot {
                                                        student,
                                                        incompat: incompat_id,
                                                        incompat_slot_index: idx,
                                                        week,
                                                    },
                                                ));
                                            }
                                            Ok(vec![lhs.geq(&LinExpr::constant(
                                                minimum_free_slots as f64,
                                            ))])
                                        },
                                    ),
                                )
                                .expect("no duplicate IncompatExcess");
                            soft_expr += crate::weights::BASE * LinExpr::var(extra_var(excess_var));
                            has_soft_terms = true;
                        }
                    }
                }
            }
        }
    }

    if has_soft_terms {
        bundle = bundle.with_minimize(1.0, soft_expr);
    }
    bundle
}
