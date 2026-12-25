use crate::extras::{MyBundle, extra_var, is_student_enrolled, weeks_for_slot};
use crate::types::{ExtraVarName, StructuralConstraint};
use crate::vars::VarEnv;
use collomatique_ilp::int_linexpr::IntLinExpr;
use std::collections::BTreeSet;

pub(super) fn build(env: &VarEnv) -> MyBundle {
    let mut bundle = MyBundle::new();

    let slots = env.all_interrog_slots();

    for i in 0..slots.len() {
        for j in (i + 1)..slots.len() {
            let a = &slots[i];
            let b = &slots[j];

            if !a.window.overlaps_with(&b.window) {
                continue;
            }

            let weeks_a: BTreeSet<_> = weeks_for_slot(env, a.slot, a.subject).into_iter().collect();
            let weeks_b: BTreeSet<_> = weeks_for_slot(env, b.slot, b.subject).into_iter().collect();

            for &week in weeks_a.intersection(&weeks_b) {
                for student in env.students.student_map.keys() {
                    if !is_student_enrolled(env, student, a.subject_id, week)
                        || !is_student_enrolled(env, student, b.subject_id, week)
                    {
                        continue;
                    }

                    let expr_a = IntLinExpr::var(extra_var(ExtraVarName::StudentAtInterrogation {
                        student,
                        slot: a.slot_id,
                        week,
                    }));
                    let expr_b = IntLinExpr::var(extra_var(ExtraVarName::StudentAtInterrogation {
                        student,
                        slot: b.slot_id,
                        week,
                    }));
                    bundle = bundle.with_constraint(
                        (expr_a + expr_b).leq(&IntLinExpr::constant(1)),
                        StructuralConstraint::OneInterrogationAtOnce {
                            student,
                            slot_a: a.slot_id,
                            slot_b: b.slot_id,
                            week,
                        }
                        .into(),
                    );
                }
            }
        }
    }

    bundle
}
