use collomatique_constraints_colloscopes::{ConfiguredIrModel, lower_to_ilp_problem};

pub fn export_to_mps_sync<V, C, P>(
    problem: &collomatique_ilp::Problem<V, C, P>,
    path: &std::path::Path,
) -> Result<(), anyhow::Error>
where
    V: collomatique_ilp::UsableData,
    C: collomatique_ilp::UsableData,
    P: collomatique_ilp::mat_repr::ProblemRepr<V>,
{
    let names = collomatique_mps::generate_names(problem);
    let mps_content = collomatique_mps::generate_mps(problem, &names);
    std::fs::write(path, mps_content)?;
    Ok(())
}

pub fn export_ir_to_mps(
    ir: &ConfiguredIrModel,
    checker: bool,
    path: &std::path::Path,
) -> Result<(), anyhow::Error> {
    let stripped;
    let target = if checker {
        stripped = ir.without_objectives();
        &stripped
    } else {
        ir
    };
    let problem = lower_to_ilp_problem(target)?;
    export_to_mps_sync(&problem, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::{BTreeMap, BTreeSet};
    use std::num::NonZeroU32;
    use std::path::PathBuf;

    use collomatique_constraints_colloscopes::{
        GroupListRecompute, GroupListSolveData, SolveConfig,
    };
    use collomatique_state_colloscopes::assignments::Assignments;
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters, GroupLists};
    use collomatique_state_colloscopes::ids::Id as _;
    use collomatique_state_colloscopes::periods::Periods;
    use collomatique_state_colloscopes::slots::{Slot, Slots};
    use collomatique_state_colloscopes::students::{Student, Students};
    use collomatique_state_colloscopes::subjects::Subjects;
    use collomatique_state_colloscopes::teachers::{Teacher, Teachers};
    use collomatique_state_colloscopes::weeks::{WeekDesc, Weeks};
    use collomatique_state_colloscopes::{
        Data, GroupListId, InnerData, NonEmptyRangeInclusive, PeriodId, PersonWithContact, SlotId,
        StudentId, Subject, SubjectId, SubjectInterrogationParameters, SubjectParameters,
        SubjectPeriodicity, TeacherId, WeekId,
    };

    fn make_anchored_ir() -> ConfiguredIrModel {
        let p0 = unsafe { PeriodId::new(1) };
        let w0 = unsafe { WeekId::new(10) };
        let w1 = unsafe { WeekId::new(11) };
        let subj0 = unsafe { SubjectId::new(20) };
        let teacher0 = unsafe { TeacherId::new(30) };
        let slot0 = unsafe { SlotId::new(40) };
        let s0 = unsafe { StudentId::new(50) };
        let s1 = unsafe { StudentId::new(51) };
        let gl0 = unsafe { GroupListId::new(60) };

        let nz = |n: u32| NonZeroU32::new(n).unwrap();
        let range = |lo: u32, hi: u32| NonEmptyRangeInclusive::try_from(nz(lo)..=nz(hi)).unwrap();
        let person = |firstname: &str, surname: &str| PersonWithContact {
            firstname: firstname.to_owned(),
            surname: surname.to_owned(),
            tel: None,
            email: None,
        };

        let mut inner = InnerData::default();
        inner.params.periods = Periods::from_ordered_ids(None, vec![p0]).unwrap();
        inner.params.weeks = Weeks::from_period_rows(vec![(
            p0,
            vec![(w0, WeekDesc::new(true)), (w1, WeekDesc::new(true))],
        )])
        .unwrap();
        inner.params.subjects = Subjects {
            ordered_subject_list: vec![(
                subj0,
                Subject {
                    parameters: SubjectParameters {
                        name: "Maths".to_owned(),
                        interrogation_parameters: Some(SubjectInterrogationParameters {
                            students_per_group: range(1, 2),
                            groups_per_interrogation: range(1, 1),
                            duration: collomatique_time::NonZeroMinutes::new(60).unwrap(),
                            take_duration_into_account: true,
                            periodicity: SubjectPeriodicity::ExactlyPeriodic {
                                periodicity_in_weeks: nz(2),
                            },
                        }),
                    },
                    excluded_periods: BTreeSet::new(),
                    week_pattern: None,
                },
            )]
            .try_into()
            .unwrap(),
        };
        inner.params.teachers = Teachers {
            teacher_map: [(
                teacher0,
                Teacher {
                    desc: person("Alice", "Euler"),
                    subjects: BTreeSet::from([subj0]),
                },
            )]
            .into_iter()
            .collect(),
        };
        let slot_start = collomatique_time::SlotStart {
            weekday: collomatique_time::Weekday(chrono::Weekday::Mon),
            start_time: collomatique_time::WholeMinuteTime::new(
                chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
            )
            .unwrap(),
        };
        inner.params.slots = Slots::from_subject_rows(vec![(
            subj0,
            vec![(
                slot0,
                Slot {
                    subject_id: subj0,
                    teacher_id: teacher0,
                    start_time: slot_start,
                    extra_info: String::new(),
                    week_pattern: None,
                    cost: 0,
                },
            )],
        )])
        .unwrap();
        inner.params.students = Students {
            student_map: [
                (
                    s0,
                    Student {
                        desc: person("Bob", "Alpha"),
                        excluded_periods: BTreeSet::new(),
                    },
                ),
                (
                    s1,
                    Student {
                        desc: person("Clara", "Beta"),
                        excluded_periods: BTreeSet::new(),
                    },
                ),
            ]
            .into_iter()
            .collect(),
        };
        inner.params.assignments = Assignments {
            map: [((p0, subj0), BTreeSet::from([s0, s1]))]
                .into_iter()
                .collect(),
        };
        inner.params.group_lists = GroupLists {
            group_list_map: [(
                gl0,
                GroupList::from_params(GroupListParameters {
                    name: "Groupes".to_owned(),
                    students_per_group: range(1, 2),
                    group_names: vec![None, None],
                }),
            )]
            .into_iter()
            .collect(),
            subjects_associations: [((p0, subj0), gl0)].into_iter().collect(),
        };
        inner
            .colloscope
            .set_interrogation(slot0, w0, BTreeSet::from([0]));
        inner
            .colloscope
            .set_interrogation(slot0, w1, BTreeSet::from([1]));
        inner
            .colloscope
            .set_group_list(gl0, [(s0, 0), (s1, 1)].into_iter().collect());

        let data = Data::from_inner_data(inner).expect("valid synthetic fixture");
        let config = SolveConfig {
            group_lists: BTreeMap::from([(
                gl0,
                GroupListSolveData {
                    recompute: Some(GroupListRecompute {
                        previous_values_as_objective: true,
                    }),
                },
            )]),
            ..SolveConfig::default()
        };
        config
            .build_ir(data.get_inner_data(), &mut |_| {})
            .expect("anchored IR builds")
    }

    fn count_rows(mps: &str) -> usize {
        mps.lines()
            .skip_while(|line| *line != "ROWS")
            .skip(1)
            .take_while(|line| line.starts_with(' '))
            .count()
    }

    fn count_column_obj_entries(mps: &str) -> usize {
        mps.lines()
            .skip_while(|line| *line != "COLUMNS")
            .skip(1)
            .take_while(|line| line.starts_with(' '))
            .filter(|line| {
                let mut parts = line.split_whitespace();
                matches!(
                    (parts.next(), parts.next(), parts.next(), parts.next()),
                    (Some(_), Some("obj"), Some(_), None)
                )
            })
            .count()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "collomatique-gtk4-diagnostics-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn export_ir_to_mps_full_vs_checker_and_missing_parent() {
        let ir = make_anchored_ir();
        let dir = temp_dir("export-ir-to-mps");
        let full_path = dir.join("full.mps");
        let checker_path = dir.join("checker.mps");

        export_ir_to_mps(&ir, false, &full_path).expect("full export succeeds");
        export_ir_to_mps(&ir, true, &checker_path).expect("checker export succeeds");

        let full_text = std::fs::read_to_string(&full_path).expect("read full.mps");
        let checker_text = std::fs::read_to_string(&checker_path).expect("read checker.mps");

        for text in [&full_text, &checker_text] {
            assert!(text.starts_with("NAME"));
            for section in ["OBJSENSE", "ROWS", "COLUMNS", "RHS"] {
                assert!(
                    text.contains(&format!("\n{section}\n")),
                    "missing MPS section {section}"
                );
            }
            assert!(text.trim_end().ends_with("ENDATA"));
        }

        assert!(checker_text.len() < full_text.len());
        assert!(count_rows(&checker_text) < count_rows(&full_text));
        assert!(count_column_obj_entries(&full_text) > 0);
        assert_eq!(count_column_obj_entries(&checker_text), 0);

        let missing = dir.join("nonexistent-subdir").join("out.mps");
        assert!(export_ir_to_mps(&ir, false, &missing).is_err());

        std::fs::remove_dir_all(&dir).expect("clean temp dir");
    }
}
