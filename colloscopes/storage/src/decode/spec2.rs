//! Spec-2 decode submodule
//!
//! The name is historical: the pipeline reads spec-2 files and every
//! later revision, each of which is a superset — a block introduced by
//! spec 3 simply carries its own `minimum_spec_version`.
//!
//! This module builds an [InnerData] from the raw entries of such a
//! document, in two layers:
//!
//! 1. [collect_blocks]: sort the entries into typed blocks. Unknown
//!    block names go through the forward-compatibility rules (spec §5);
//!    known block payloads are parsed with the format structs, which
//!    enforce every local validity rule.
//! 2. [reconstruct]: rebuild the in-memory [InnerData] from the blocks,
//!    completing everything the file deliberately omits (absent blocks,
//!    derived key sets).
//!
//! Layer 2 diagnoses every constraint of the spec, so the document it
//! returns should also satisfy the in-memory invariants — the storage
//! test suite holds this module to that by running
//! [Data](collomatique_state_colloscopes::Data)`::from_inner_data` on
//! what it decodes. The type does not prove it: the gate belongs to the
//! callers that need a `Data`, and they own its (theoretically
//! unreachable) rejection path.

use std::collections::{BTreeMap, BTreeSet};

use super::{Caveat, DecodeError, IdKind, LegacyDataIgnored, RowKey};
use crate::format::{self, BlockName, Blocks};
use crate::json::{CURRENT_SPEC_VERSION, RawEntry, Version};

use collomatique_state_colloscopes as mem;
use mem::ids::Id;
use mem::{
    GroupListId, IncompatId, InnerData, PairingRuleId, PeriodId, SlotId, SlotPairingRuleId,
    StudentId, SubjectId, TeacherId, WeekId, WeekPatternId,
};

pub fn decode(
    entries: &[RawEntry],
    version: &Version,
    caveats: &mut BTreeSet<Caveat>,
) -> Result<InnerData, DecodeError> {
    let blocks = collect_blocks(entries, version, caveats)?;
    // The decoder has diagnosed every constraint of the spec by now (the
    // id-space rules of §3, and every dangling reference and semantic
    // condition of §4), so the document returned here should always pass
    // the in-memory invariant gate. Running that gate is the caller's
    // business: whoever needs a Data decides what a rejection — a bug in
    // this crate, not a bad file — means for them.
    reconstruct(blocks, caveats)
}

fn store_block<T>(slot: &mut Option<T>, value: T, name: &'static str) -> Result<(), DecodeError> {
    if slot.is_some() {
        return Err(DecodeError::DuplicatedBlock(name));
    }
    *slot = Some(value);
    Ok(())
}

impl format::Blocks {
    fn store(&mut self, block: format::Block) -> Result<(), DecodeError> {
        let name = block.name().as_str();
        use format::Block;
        match block {
            Block::GeneralPlanning(b) => store_block(&mut self.general_planning, b, name),
            Block::Subjects(b) => store_block(&mut self.subjects, b, name),
            Block::Teachers(b) => store_block(&mut self.teachers, b, name),
            Block::Students(b) => store_block(&mut self.students, b, name),
            Block::Assignments(b) => store_block(&mut self.assignments, b, name),
            Block::WeekPatterns(b) => store_block(&mut self.week_patterns, b, name),
            Block::Slots(b) => store_block(&mut self.slots, b, name),
            Block::Incompatibilities(b) => store_block(&mut self.incompatibilities, b, name),
            Block::GroupLists(b) => store_block(&mut self.group_lists, b, name),
            Block::GroupListAssociations(b) => {
                store_block(&mut self.group_list_associations, b, name)
            }
            Block::Pairings(b) => store_block(&mut self.pairings, b, name),
            Block::SlotPairings(b) => store_block(&mut self.slot_pairings, b, name),
            Block::Settings(b) => store_block(&mut self.settings, b, name),
            Block::Balancing(b) => store_block(&mut self.balancing, b, name),
            Block::Colloscope(b) => store_block(&mut self.colloscope, b, name),
            Block::ExportConfig(b) => store_block(&mut self.export_config, b, name),
            Block::SubjectWeekPatterns(b) => store_block(&mut self.subject_week_patterns, b, name),
            Block::DisplayConfig(b) => store_block(&mut self.display_config, b, name),
            Block::IncompatLevels(b) => store_block(&mut self.incompat_levels, b, name),
            Block::IncompatOverrides(b) => store_block(&mut self.incompat_overrides, b, name),
            Block::ExportSettings(b) => store_block(&mut self.export_settings, b, name),
            Block::UnifiedGroupLists(b) => store_block(&mut self.unified_group_lists, b, name),
        }
    }
}

fn collect_blocks(
    entries: &[RawEntry],
    version: &Version,
    caveats: &mut BTreeSet<Caveat>,
) -> Result<Blocks, DecodeError> {
    let mut blocks = Blocks::default();

    for entry in entries {
        let content_map = serde_json::from_str::<BTreeMap<String, &serde_json::value::RawValue>>(
            entry.content.get(),
        )
        .map_err(|_| DecodeError::MalformedEntryContent)?;
        if content_map.len() != 1 {
            return Err(DecodeError::MalformedEntryContent);
        }
        let name = content_map
            .keys()
            .next()
            .expect("Content map has exactly one key");

        let Some(block_name) = BlockName::from_name(name) else {
            // Unknown block name: forward-compatibility rules (spec §5).
            // A block claiming a spec level we fully support cannot be
            // legitimately unknown — the name is probably a typo.
            if entry.minimum_spec_version <= CURRENT_SPEC_VERSION {
                return Err(DecodeError::ProbablyIllformedEntry);
            }
            if entry.needed_entry {
                return Err(DecodeError::UnknownNeededEntry(version.clone()));
            }
            caveats.insert(Caveat::UnknownEntry {
                block_name: name.clone(),
                minimum_spec_version: entry.minimum_spec_version,
            });
            continue;
        };

        // Both canonical envelope values are frozen per block name (spec §2):
        // see the two `BlockName::canonical_*` methods.
        if entry.minimum_spec_version != block_name.canonical_spec_version()
            || entry.needed_entry != block_name.canonical_needed_entry()
        {
            return Err(DecodeError::MismatchedSpecRequirementInEntry(
                block_name.as_str(),
            ));
        }

        match serde_json::from_str::<format::Block>(entry.content.get()) {
            Ok(block) => blocks.store(block)?,
            Err(error) => {
                return Err(DecodeError::IllformedBlock {
                    block: block_name.as_str(),
                    detail: error.to_string(),
                });
            }
        }
    }

    // Spec §2 / §4.16: legacy `ExportConfig` cannot coexist with either of
    // its spec-3 replacements (`DisplayConfig`, `ExportSettings`).
    if blocks.export_config.is_some() {
        if blocks.display_config.is_some() {
            return Err(DecodeError::ConflictingBlocks {
                first: BlockName::ExportConfig.as_str(),
                second: BlockName::DisplayConfig.as_str(),
            });
        }
        if blocks.export_settings.is_some() {
            return Err(DecodeError::ConflictingBlocks {
                first: BlockName::ExportConfig.as_str(),
                second: BlockName::ExportSettings.as_str(),
            });
        }
    }

    // Spec §2 / §4.9 / §4.22: legacy `GroupLists` cannot coexist with its
    // spec-3 replacement `UnifiedGroupLists`.
    if blocks.group_lists.is_some() && blocks.unified_group_lists.is_some() {
        return Err(DecodeError::ConflictingBlocks {
            first: BlockName::GroupLists.as_str(),
            second: BlockName::UnifiedGroupLists.as_str(),
        });
    }

    Ok(blocks)
}

/// Builds an id from its file value
///
/// # Safety of the underlying call
///
/// Building unchecked ids is exactly the decoder's job: uniqueness and
/// referential validity of every id are checked by [reconstruct] on the
/// fully reconstructed data.
fn id<I: Id>(value: u64) -> I {
    unsafe { I::new(value) }
}

fn id_set<I: Id>(ids: crate::format::keyed::UniqueVec<u64>) -> BTreeSet<I> {
    ids.into_inner().into_iter().map(id).collect()
}

fn weekday(day: format::scalars::Weekday) -> collomatique_time::Weekday {
    use format::scalars::Weekday as FormatWeekday;
    collomatique_time::Weekday(match day {
        FormatWeekday::Monday => chrono::Weekday::Mon,
        FormatWeekday::Tuesday => chrono::Weekday::Tue,
        FormatWeekday::Wednesday => chrono::Weekday::Wed,
        FormatWeekday::Thursday => chrono::Weekday::Thu,
        FormatWeekday::Friday => chrono::Weekday::Fri,
        FormatWeekday::Saturday => chrono::Weekday::Sat,
        FormatWeekday::Sunday => chrono::Weekday::Sun,
    })
}

fn time_of_day(time: format::scalars::TimeOfDay) -> collomatique_time::WholeMinuteTime {
    collomatique_time::WholeMinuteTime::new(
        chrono::NaiveTime::from_hms_opt(time.hour().into(), time.minute().into(), 0)
            .expect("Format time of day is within range"),
    )
    .expect("Format time of day is on a whole minute")
}

fn range<T: Ord + Clone>(range: format::scalars::Range<T>) -> mem::NonEmptyRangeInclusive<T> {
    let (min, max) = range.into_min_max();
    mem::NonEmptyRangeInclusive::new(min..=max)
        .expect("format::scalars::Range guarantees min <= max")
}

fn soft_param<T>(param: format::scalars::SoftParam<T>) -> mem::soft_param::SoftParam<T> {
    mem::soft_param::SoftParam {
        soft: param.soft,
        value: param.value,
    }
}

fn soft_flag(flag: format::scalars::SoftFlag) -> mem::soft_param::SoftParam<()> {
    mem::soft_param::SoftParam {
        soft: flag.soft,
        value: (),
    }
}

/// Walks every *defining* id of the document — the ids that create an
/// entity, not the ids that reference one — with the name of the block
/// that defines it, in the canonical §2 block order. The eleven defining
/// kinds are: periods, weeks, subjects, teachers, students, week patterns,
/// slots, incompatibilities, group lists, pairing rules, slot pairing
/// rules.
///
/// In a valid file every reference id is also a defining id, so the
/// defining ids of each block bound the whole id space; a reference id
/// outside that set is dangling and rejected as such regardless.
fn for_each_defining_id(blocks: &Blocks, f: &mut impl FnMut(&'static str, u64)) {
    if let Some(b) = &blocks.general_planning {
        for period in &b.periods {
            f(BlockName::GeneralPlanning.as_str(), period.id);
            for week in &period.weeks {
                f(BlockName::GeneralPlanning.as_str(), week.id);
            }
        }
    }
    if let Some(b) = &blocks.subjects {
        for subject in b.iter() {
            f(BlockName::Subjects.as_str(), subject.id);
        }
    }
    if let Some(b) = &blocks.teachers {
        for teacher in b.iter() {
            f(BlockName::Teachers.as_str(), teacher.id);
        }
    }
    if let Some(b) = &blocks.students {
        for student in b.iter() {
            f(BlockName::Students.as_str(), student.id);
        }
    }
    if let Some(b) = &blocks.week_patterns {
        for week_pattern in b.iter() {
            f(BlockName::WeekPatterns.as_str(), week_pattern.id);
        }
    }
    if let Some(b) = &blocks.slots {
        for subject_slots in b.iter() {
            for slot in &subject_slots.slots {
                f(BlockName::Slots.as_str(), slot.id);
            }
        }
    }
    if let Some(b) = &blocks.incompatibilities {
        for incompat in b.iter() {
            f(BlockName::Incompatibilities.as_str(), incompat.id);
        }
    }
    if let Some(b) = &blocks.group_lists {
        for group_list in b.iter() {
            f(BlockName::GroupLists.as_str(), group_list.id);
        }
    }
    if let Some(b) = &blocks.pairings {
        for pairing in b.iter() {
            f(BlockName::Pairings.as_str(), pairing.id);
        }
    }
    if let Some(b) = &blocks.slot_pairings {
        for slot_pairing in b.iter() {
            f(BlockName::SlotPairings.as_str(), slot_pairing.id);
        }
    }
    if let Some(b) = &blocks.unified_group_lists {
        for group_list in b.iter() {
            f(BlockName::UnifiedGroupLists.as_str(), group_list.id);
        }
    }
}

/// Metadata extracted from a spec-2 `GroupLists` block for cross-block
/// validation against `Colloscope` and post-validation migration caveats.
#[derive(Default)]
struct LegacyGroupListsMeta {
    prefilled_ids: BTreeSet<GroupListId>,
    prefilled_placements: BTreeMap<GroupListId, BTreeMap<StudentId, u32>>,
    automatic_excluded: BTreeMap<GroupListId, BTreeSet<StudentId>>,
}

fn reconstruct(blocks: Blocks, caveats: &mut BTreeSet<Caveat>) -> Result<InnerData, DecodeError> {
    // The two id-space rules of spec §3 in one walk over the defining ids:
    // every id is at most 2^63 - 1, and an id value is defined at most once
    // across the whole file. Same-block duplicates keep the established
    // per-block diagnostic.
    let mut seen: BTreeMap<u64, &'static str> = BTreeMap::new();
    let mut first_error = None;
    for_each_defining_id(&blocks, &mut |block, id| {
        if first_error.is_some() {
            return;
        }
        if id > (u64::MAX >> 1) {
            first_error = Some(DecodeError::IdAboveCeiling { block, id });
            return;
        }
        if let Some(&first) = seen.get(&id) {
            first_error = Some(if first == block {
                DecodeError::DuplicatedIdInBlock { block, id }
            } else {
                DecodeError::DuplicatedIdAcrossBlocks {
                    first,
                    second: block,
                    id,
                }
            });
            return;
        }
        seen.insert(id, block);
    });
    if let Some(error) = first_error {
        return Err(error);
    }
    let (periods, weeks) = reconstruct_periods(blocks.general_planning.unwrap_or_default())?;
    let mut subjects = reconstruct_subjects(blocks.subjects.unwrap_or_default(), &periods)?;
    let teachers = reconstruct_teachers(blocks.teachers.unwrap_or_default(), &subjects)?;
    let students = reconstruct_students(blocks.students.unwrap_or_default(), &periods)?;
    let assignments = reconstruct_assignments(
        blocks.assignments.unwrap_or_default(),
        &periods,
        &subjects,
        &students,
    )?;
    let week_patterns =
        reconstruct_week_patterns(blocks.week_patterns.unwrap_or_default(), &weeks)?;
    // The subject rows are complete only once the week patterns exist, so
    // the `SubjectWeekPatterns` block is applied on top of them here rather
    // than inside `reconstruct_subjects`.
    reconstruct_subject_week_patterns(
        blocks.subject_week_patterns.unwrap_or_default(),
        &mut subjects,
        &week_patterns,
    )?;
    let slots = reconstruct_slots(
        blocks.slots.unwrap_or_default(),
        &subjects,
        &teachers,
        &week_patterns,
    )?;
    let mut incompats = reconstruct_incompats(
        blocks.incompatibilities.unwrap_or_default(),
        &subjects,
        &week_patterns,
    )?;
    reconstruct_incompat_levels(blocks.incompat_levels.unwrap_or_default(), &mut incompats)?;
    reconstruct_incompat_overrides(
        blocks.incompat_overrides.unwrap_or_default(),
        &mut incompats,
        &periods,
        &students,
        &assignments,
    )?;
    let (group_lists, legacy_group_lists_meta) = if let Some(unified) = blocks.unified_group_lists {
        let group_lists = reconstruct_unified_group_lists(
            unified,
            blocks.group_list_associations.unwrap_or_default(),
            &periods,
            &subjects,
        )?;
        (group_lists, LegacyGroupListsMeta::default())
    } else {
        reconstruct_legacy_group_lists(
            blocks.group_lists.unwrap_or_default(),
            blocks.group_list_associations.unwrap_or_default(),
            &periods,
            &subjects,
            &students,
        )?
    };
    let settings = reconstruct_settings(blocks.settings.unwrap_or_default(), &students)?;
    let pairings = reconstruct_pairings(blocks.pairings.unwrap_or_default(), &subjects, &periods)?;
    let slot_pairings =
        reconstruct_slot_pairings(blocks.slot_pairings.unwrap_or_default(), &slots, &periods)?;
    let balancing = reconstruct_balancing(blocks.balancing.unwrap_or_default(), &subjects)?;

    let params = mem::colloscope_params::Parameters {
        periods,
        weeks,
        subjects,
        teachers,
        students,
        assignments,
        week_patterns,
        slots,
        incompats,
        group_lists,
        settings,
        pairings,
        slot_pairings,
        balancing,
    };

    let colloscope = reconstruct_colloscope(
        blocks.colloscope.unwrap_or_default(),
        &params,
        &legacy_group_lists_meta,
    )?;

    let (display_config, export_config) = if let Some(legacy) = blocks.export_config {
        migrate_legacy_export_config(legacy, &params, caveats)
    } else {
        let display_config = reconstruct_display_config(
            blocks.display_config.unwrap_or_default(),
            &params.weeks,
            &params.slots,
        )?;
        let export_config = reconstruct_export_settings(blocks.export_settings.unwrap_or_default());
        (display_config, export_config)
    };

    // Emit migration caveats for spec-2 automatic group lists whose
    // `excluded_students` complement differs from the derived concerned set
    // S(L), only after all fallible reconstruction steps have succeeded so
    // `caveats` is never mutated on an `Err` path.
    if !legacy_group_lists_meta.automatic_excluded.is_empty() {
        let all_students: BTreeSet<StudentId> = params.students.student_map.keys().collect();
        for (gl_id, excluded) in &legacy_group_lists_meta.automatic_excluded {
            let legacy_included: BTreeSet<StudentId> =
                all_students.difference(excluded).copied().collect();
            let concerned = params.concerned_students_for_group_list(*gl_id);
            if legacy_included != concerned {
                let group_list_name = params
                    .group_lists
                    .group_list_map
                    .get(gl_id)
                    .expect("group list exists")
                    .params()
                    .name
                    .clone();
                caveats.insert(Caveat::LegacyDataIgnored(
                    LegacyDataIgnored::GroupListExcludedStudents { group_list_name },
                ));
            }
        }
    }

    Ok(InnerData {
        params,
        colloscope,
        display_config,
        export_config,
    })
}

fn reconstruct_periods(
    block: format::general_planning::GeneralPlanning,
) -> Result<(mem::periods::Periods, mem::weeks::Weeks), DecodeError> {
    let first_week = block.first_week.map(|date| {
        collomatique_time::WeekStart::new(date.date()).expect("Format week start date is a Monday")
    });
    let rows = block
        .periods
        .into_iter()
        .map(|period| {
            (
                id(period.id),
                period
                    .weeks
                    .into_iter()
                    .map(|week| {
                        (
                            id::<WeekId>(week.id),
                            mem::weeks::WeekDesc {
                                interrogations: week.interrogations,
                                annotation: week.annotation,
                            },
                        )
                    })
                    .collect(),
            )
        })
        .collect::<Vec<(PeriodId, Vec<(WeekId, mem::weeks::WeekDesc)>)>>();

    // The period set is exactly the week-row keys by construction, so the
    // two containers are built from the same rows: periods carry only the
    // ordered ids, weeks carry the per-period ordering and the week table.
    let period_ids = rows.iter().map(|(id, _)| *id).collect();
    let periods = mem::periods::Periods::from_ordered_ids(first_week, period_ids).map_err(|e| {
        DecodeError::DuplicatedIdInBlock {
            block: BlockName::GeneralPlanning.as_str(),
            id: e.0.inner(),
        }
    })?;
    // Defensive: a week id repeated inside the block was already caught by
    // the id-space sweep in [reconstruct].
    let weeks = mem::weeks::Weeks::from_period_rows(rows).map_err(|e| {
        DecodeError::DuplicatedIdInBlock {
            block: BlockName::GeneralPlanning.as_str(),
            id: e.0.inner(),
        }
    })?;
    Ok((periods, weeks))
}

fn reconstruct_subjects(
    block: format::subjects::Subjects,
    periods: &mem::periods::Periods,
) -> Result<mem::subjects::Subjects, DecodeError> {
    let mut rows = Vec::new();
    for subject in block {
        for &period_raw in subject.excluded_periods.iter() {
            if periods
                .find_period_position(id::<PeriodId>(period_raw))
                .is_none()
            {
                return Err(DecodeError::DanglingReference {
                    block: BlockName::Subjects.as_str(),
                    row: RowKey::Id(subject.id),
                    referenced: IdKind::Period,
                    id: period_raw,
                });
            }
        }
        rows.push((
            id(subject.id),
            mem::subjects::Subject {
                parameters: mem::subjects::SubjectParameters {
                    name: subject.name,
                    interrogation_parameters: subject
                        .interrogation_parameters
                        .map(interrogation_parameters),
                },
                excluded_periods: id_set(subject.excluded_periods),
                week_pattern: None,
            },
        ));
    }
    let ordered_subject_list = rows.try_into().map_err(
        |e: collomatique_state::tables::DuplicatedIdError<SubjectId>| {
            DecodeError::DuplicatedIdInBlock {
                block: BlockName::Subjects.as_str(),
                id: e.0.inner(),
            }
        },
    )?;

    Ok(mem::subjects::Subjects {
        ordered_subject_list,
    })
}

fn interrogation_parameters(
    params: format::subjects::InterrogationParameters,
) -> mem::subjects::SubjectInterrogationParameters {
    mem::subjects::SubjectInterrogationParameters {
        students_per_group: range(params.students_per_group),
        groups_per_interrogation: range(params.groups_per_interrogation),
        duration: params.duration_minutes.get().into(),
        take_duration_into_account: params.take_duration_into_account,
        periodicity: periodicity(params.periodicity),
    }
}

fn periodicity(periodicity: format::subjects::Periodicity) -> mem::subjects::SubjectPeriodicity {
    use format::subjects::Periodicity as FormatPeriodicity;
    use mem::subjects::SubjectPeriodicity;
    match periodicity {
        FormatPeriodicity::OnceForEveryBlockOfWeeks(v) => {
            SubjectPeriodicity::OnceForEveryBlockOfWeeks {
                weeks_per_block: v.weeks_per_block,
                minimum_week_separation: v.minimum_week_separation,
            }
        }
        FormatPeriodicity::ExactlyPeriodic(v) => SubjectPeriodicity::ExactlyPeriodic {
            periodicity_in_weeks: v.periodicity_in_weeks,
        },
        FormatPeriodicity::AmountInYear(v) => SubjectPeriodicity::AmountInYear {
            interrogation_count_in_year: range(v.interrogation_count_in_year),
            minimum_week_separation: v.minimum_week_separation,
        },
        FormatPeriodicity::AmountForEveryArbitraryBlock(v) => {
            SubjectPeriodicity::AmountForEveryArbitraryBlock {
                blocks: v
                    .blocks
                    .into_iter()
                    .map(|block| mem::subjects::WeekBlock {
                        delay_in_weeks: block.delay_in_weeks,
                        size_in_weeks: block.size_in_weeks,
                        interrogation_count_in_block: range(block.interrogation_count_in_block),
                    })
                    .collect(),
                minimum_week_separation: v.minimum_week_separation,
            }
        }
    }
}

fn reconstruct_teachers(
    block: format::teachers::Teachers,
    subjects: &mem::subjects::Subjects,
) -> Result<mem::teachers::Teachers, DecodeError> {
    let mut teacher_map = BTreeMap::new();
    for teacher in block.into_inner() {
        for &subject_raw in teacher.subjects.iter() {
            let Some(subject) = subjects.find_subject(id::<SubjectId>(subject_raw)) else {
                return Err(DecodeError::DanglingReference {
                    block: BlockName::Teachers.as_str(),
                    row: RowKey::Id(teacher.id),
                    referenced: IdKind::Subject,
                    id: subject_raw,
                });
            };
            // §4.3: a teacher's subjects all have interrogations.
            if subject.parameters.interrogation_parameters.is_none() {
                return Err(DecodeError::TeacherSubjectWithoutInterrogations {
                    teacher_id: teacher.id,
                    subject_id: subject_raw,
                });
            }
        }
        teacher_map.insert(
            id::<TeacherId>(teacher.id),
            mem::teachers::Teacher {
                desc: mem::PersonWithContact {
                    surname: teacher.surname,
                    firstname: teacher.firstname,
                    tel: teacher.tel,
                    email: teacher.email,
                },
                subjects: id_set(teacher.subjects),
            },
        );
    }
    Ok(mem::teachers::Teachers {
        teacher_map: teacher_map.into(),
    })
}

fn reconstruct_students(
    block: format::students::Students,
    periods: &mem::periods::Periods,
) -> Result<mem::students::Students, DecodeError> {
    let mut student_map = BTreeMap::new();
    for student in block.into_inner() {
        for &period_raw in student.excluded_periods.iter() {
            if periods
                .find_period_position(id::<PeriodId>(period_raw))
                .is_none()
            {
                return Err(DecodeError::DanglingReference {
                    block: BlockName::Students.as_str(),
                    row: RowKey::Id(student.id),
                    referenced: IdKind::Period,
                    id: period_raw,
                });
            }
        }
        student_map.insert(
            id::<StudentId>(student.id),
            mem::students::Student {
                desc: mem::PersonWithContact {
                    surname: student.surname,
                    firstname: student.firstname,
                    tel: student.tel,
                    email: student.email,
                },
                excluded_periods: id_set(student.excluded_periods),
            },
        );
    }
    Ok(mem::students::Students {
        student_map: student_map.into(),
    })
}

fn reconstruct_assignments(
    block: format::assignments::Assignments,
    periods: &mem::periods::Periods,
    subjects: &mem::subjects::Subjects,
    students: &mem::students::Students,
) -> Result<mem::assignments::Assignments, DecodeError> {
    // Sparse canonical form: a row is stored iff at least one student is
    // assigned (spec §4.5). An explicitly-empty row in the file decodes to an
    // absent row — the two are indistinguishable once loaded.
    let mut entries: Vec<((PeriodId, SubjectId), BTreeSet<StudentId>)> = Vec::new();
    for row in block.into_inner() {
        let period_id = id::<PeriodId>(row.period_id);
        if periods.find_period_position(period_id).is_none() {
            // An empty assignments row keyed by an unknown period decodes to an
            // absent row (canonical-absent rule) and would otherwise vanish
            // silently before the final gate can see it, so it is rejected here.
            return Err(DecodeError::UnknownPeriodInAssignments(row.period_id));
        }
        // Same reasoning for the subject half of the key: an empty row keyed
        // outside the derived set (unknown subject, or subject excluded from
        // this period) would vanish before the final gate can see it (§4.5).
        let subject_id = id::<SubjectId>(row.subject_id);
        let Some(subject) = subjects.find_subject(subject_id) else {
            return Err(DecodeError::UnknownSubjectInAssignments(row.subject_id));
        };
        if subject.excluded_periods.contains(&period_id) {
            return Err(DecodeError::AssignmentOnExcludedPeriod {
                period_id: row.period_id,
                subject_id: row.subject_id,
            });
        }
        for &student_raw in row.students.iter() {
            let Some(student) = students.student_map.get(&id::<StudentId>(student_raw)) else {
                return Err(DecodeError::DanglingReference {
                    block: BlockName::Assignments.as_str(),
                    row: RowKey::PeriodSubject {
                        period_id: row.period_id,
                        subject_id: row.subject_id,
                    },
                    referenced: IdKind::Student,
                    id: student_raw,
                });
            };
            // §4.5: an assigned student is present for the row's period.
            if student.excluded_periods.contains(&period_id) {
                return Err(DecodeError::AssignedStudentExcludedFromPeriod {
                    period_id: row.period_id,
                    subject_id: row.subject_id,
                    student_id: student_raw,
                });
            }
        }
        let assigned_students = id_set(row.students);
        if assigned_students.is_empty() {
            // Neutral row: drop it to keep the canonical (absent) form.
            continue;
        }
        entries.push(((period_id, subject_id), assigned_students));
    }

    Ok(mem::assignments::Assignments {
        map: entries.into_iter().collect(),
    })
}

fn reconstruct_week_patterns(
    block: format::week_patterns::WeekPatterns,
    weeks: &mem::weeks::Weeks,
) -> Result<mem::week_patterns::WeekPatterns, DecodeError> {
    let week_pattern_map = block
        .into_inner()
        .into_iter()
        .map(|week_pattern| {
            for &week_raw in week_pattern.excluded_weeks.iter() {
                if weeks.find_week(id::<WeekId>(week_raw)).is_none() {
                    return Err(DecodeError::DanglingReference {
                        block: BlockName::WeekPatterns.as_str(),
                        row: RowKey::Id(week_pattern.id),
                        referenced: IdKind::Week,
                        id: week_raw,
                    });
                }
            }
            Ok((
                id::<WeekPatternId>(week_pattern.id),
                mem::week_patterns::WeekPattern {
                    name: week_pattern.name,
                    excluded_weeks: id_set(week_pattern.excluded_weeks),
                },
            ))
        })
        .collect::<Result<_, _>>()?;

    Ok(mem::week_patterns::WeekPatterns { week_pattern_map })
}

fn reconstruct_subject_week_patterns(
    block: format::subject_week_patterns::SubjectWeekPatterns,
    subjects: &mut mem::subjects::Subjects,
    week_patterns: &mem::week_patterns::WeekPatterns,
) -> Result<(), DecodeError> {
    for row in block.into_inner() {
        if week_patterns
            .week_pattern_map
            .get(&id::<WeekPatternId>(row.week_pattern_id))
            .is_none()
        {
            return Err(DecodeError::DanglingReference {
                block: BlockName::SubjectWeekPatterns.as_str(),
                row: RowKey::Id(row.subject_id),
                referenced: IdKind::WeekPattern,
                id: row.week_pattern_id,
            });
        }
        let Some(subject) = subjects
            .ordered_subject_list
            .get_mut(&id::<SubjectId>(row.subject_id))
        else {
            return Err(DecodeError::DanglingReference {
                block: BlockName::SubjectWeekPatterns.as_str(),
                row: RowKey::Id(row.subject_id),
                referenced: IdKind::Subject,
                id: row.subject_id,
            });
        };
        subject.week_pattern = Some(id(row.week_pattern_id));
    }

    Ok(())
}

fn reconstruct_slots(
    block: format::slots::Slots,
    subjects: &mem::subjects::Subjects,
    teachers: &mem::teachers::Teachers,
    week_patterns: &mem::week_patterns::WeekPatterns,
) -> Result<mem::slots::Slots, DecodeError> {
    // Sparse ordering: one row per subject that has slots. An explicitly-empty
    // row in the file (a redundant neutral entry of the derived key set, spec
    // §4.7) decodes to no row, matching the canonical absent form — which is
    // why the row key is validated first, below.
    let mut rows: BTreeMap<SubjectId, Vec<(SlotId, mem::slots::Slot)>> = BTreeMap::new();

    for row in block.into_inner() {
        let subject_id = id::<SubjectId>(row.subject_id);
        // The derived key set is "subjects with interrogations" (§4.7). An
        // empty row keyed outside it would decode to absence and vanish
        // before the final gate can see it, so it is rejected here.
        let Some(subject) = subjects.find_subject(subject_id) else {
            return Err(DecodeError::UnknownSubjectInSlots(row.subject_id));
        };
        let Some(interrogation_params) = &subject.parameters.interrogation_parameters else {
            return Err(DecodeError::SlotsForSubjectWithoutInterrogations(
                row.subject_id,
            ));
        };
        let mut ordered_slots: Vec<(SlotId, mem::slots::Slot)> = Vec::new();
        for slot in row.slots {
            let Some(teacher) = teachers.teacher_map.get(&id::<TeacherId>(slot.teacher_id)) else {
                return Err(DecodeError::DanglingReference {
                    block: BlockName::Slots.as_str(),
                    row: RowKey::Id(slot.id),
                    referenced: IdKind::Teacher,
                    id: slot.teacher_id,
                });
            };
            // §4.7: the slot's teacher teaches the slot's subject.
            if !teacher.subjects.contains(&subject_id) {
                return Err(DecodeError::SlotTeacherDoesNotTeachSubject {
                    slot_id: slot.id,
                    teacher_id: slot.teacher_id,
                    subject_id: row.subject_id,
                });
            }
            if let Some(week_pattern_raw) = slot.week_pattern_id {
                if week_patterns
                    .week_pattern_map
                    .get(&id::<WeekPatternId>(week_pattern_raw))
                    .is_none()
                {
                    return Err(DecodeError::DanglingReference {
                        block: BlockName::Slots.as_str(),
                        row: RowKey::Id(slot.id),
                        referenced: IdKind::WeekPattern,
                        id: week_pattern_raw,
                    });
                }
            }
            let start_time = collomatique_time::SlotStart {
                weekday: weekday(slot.start.day),
                start_time: time_of_day(slot.start.time),
            };
            // §4.7: the slot plus its subject's interrogation duration stays
            // within the day (ending exactly at midnight is allowed).
            if collomatique_time::SlotWithDuration::new(
                start_time.clone(),
                interrogation_params.duration,
            )
            .is_none()
            {
                return Err(DecodeError::SlotOverflowsDay { slot_id: slot.id });
            }
            ordered_slots.push((
                id::<SlotId>(slot.id),
                mem::slots::Slot {
                    subject_id,
                    teacher_id: id(slot.teacher_id),
                    start_time,
                    extra_info: slot.extra_info,
                    week_pattern: slot.week_pattern_id.map(id),
                    cost: slot.cost,
                },
            ));
        }
        if ordered_slots.is_empty() {
            // Neutral row: drop it to keep the canonical (absent) form.
            continue;
        }
        rows.insert(subject_id, ordered_slots);
    }

    // A slot id duplicated across subjects would silently collapse the flat
    // slot table; detect it explicitly instead (it previously surfaced as a
    // duplicate-id invariant error).
    mem::slots::Slots::from_subject_rows(rows).map_err(|e| DecodeError::DuplicatedIdInBlock {
        block: BlockName::Slots.as_str(),
        id: e.0.inner(),
    })
}

fn text_orientation(
    orientation: format::display_config::TextOrientation,
) -> mem::display_config::TextOrientation {
    match orientation {
        format::display_config::TextOrientation::Horizontal => {
            mem::display_config::TextOrientation::Horizontal
        }
        format::display_config::TextOrientation::Vertical => {
            mem::display_config::TextOrientation::Vertical
        }
    }
}

fn reconstruct_display_config(
    block: format::display_config::DisplayConfig,
    weeks: &mem::weeks::Weeks,
    slots: &mem::slots::Slots,
) -> Result<mem::display_config::DisplayConfig, DecodeError> {
    let mut week_colors = BTreeMap::new();
    for row in block.week_colors.into_inner() {
        let week_id = id::<WeekId>(row.week_id);
        if weeks.find_week(week_id).is_none() {
            return Err(DecodeError::DanglingReference {
                block: BlockName::DisplayConfig.as_str(),
                row: RowKey::Id(row.week_id),
                referenced: IdKind::Week,
                id: row.week_id,
            });
        }
        week_colors.insert(week_id, color(row.color));
    }

    let mut slot_orientations = BTreeMap::new();
    for row in block.slot_orientations.into_inner() {
        let slot_id = id::<SlotId>(row.slot_id);
        if slots.find_slot(slot_id).is_none() {
            return Err(DecodeError::DanglingReference {
                block: BlockName::DisplayConfig.as_str(),
                row: RowKey::Id(row.slot_id),
                referenced: IdKind::Slot,
                id: row.slot_id,
            });
        }
        slot_orientations.insert(slot_id, text_orientation(row.orientation));
    }

    Ok(mem::display_config::DisplayConfig {
        palette: mem::display_config::DisplayPalette {
            background_color: color(block.background_color),
            stripes_color_enabled: block.stripes_color_enabled,
            stripes_color: color(block.stripes_color),
            no_interrogation_color: color(block.no_interrogation_color),
            annotation_color_enabled: block.annotation_color_enabled,
            annotation_color: color(block.annotation_color),
            incompat_violation_color_enabled: block.incompat_violation_color_enabled,
            incompat_violation_color: color(block.incompat_violation_color),
        },
        week_colors: week_colors.into(),
        slot_orientations: slot_orientations.into(),
    })
}

fn reconstruct_incompats(
    block: format::incompatibilities::Incompatibilities,
    subjects: &mem::subjects::Subjects,
    week_patterns: &mem::week_patterns::WeekPatterns,
) -> Result<mem::incompats::Incompats, DecodeError> {
    let mut incompat_map = BTreeMap::new();

    for row in block.into_inner() {
        if subjects
            .find_subject(id::<SubjectId>(row.subject_id))
            .is_none()
        {
            return Err(DecodeError::DanglingReference {
                block: BlockName::Incompatibilities.as_str(),
                row: RowKey::Id(row.id),
                referenced: IdKind::Subject,
                id: row.subject_id,
            });
        }
        let mut slots = Vec::new();
        for slot in row.slots {
            let start = collomatique_time::SlotStart {
                weekday: weekday(slot.day),
                start_time: time_of_day(slot.time),
            };
            // §4.8: an incompatibility slot stays within the day — the
            // in-memory type cannot even represent one crossing midnight.
            let Some(slot) =
                collomatique_time::SlotWithDuration::new(start, slot.duration_minutes.get().into())
            else {
                return Err(DecodeError::IncompatibilitySlotCrossesMidnight {
                    incompat_id: row.id,
                });
            };
            slots.push(slot);
        }

        if let Some(week_pattern_raw) = row.week_pattern_id {
            if week_patterns
                .week_pattern_map
                .get(&id::<WeekPatternId>(week_pattern_raw))
                .is_none()
            {
                return Err(DecodeError::DanglingReference {
                    block: BlockName::Incompatibilities.as_str(),
                    row: RowKey::Id(row.id),
                    referenced: IdKind::WeekPattern,
                    id: week_pattern_raw,
                });
            }
        }

        incompat_map.insert(
            id::<mem::IncompatId>(row.id),
            mem::incompats::Incompatibility {
                subject_id: id(row.subject_id),
                name: row.name,
                slots,
                minimum_free_slots: row.minimum_free_slots,
                week_pattern_id: row.week_pattern_id.map(id),
                level: mem::IncompatLevel::Hard,
            },
        );
    }

    Ok(mem::incompats::Incompats {
        incompat_map: incompat_map.into(),
        overrides: Default::default(),
    })
}

fn incompat_level(level: format::incompat_levels::IncompatLevel) -> mem::IncompatLevel {
    match level {
        format::incompat_levels::IncompatLevel::Hard => mem::IncompatLevel::Hard,
        format::incompat_levels::IncompatLevel::Soft => mem::IncompatLevel::Soft,
        format::incompat_levels::IncompatLevel::NotEnforced => mem::IncompatLevel::NotEnforced,
    }
}

fn reconstruct_incompat_levels(
    block: format::incompat_levels::IncompatLevels,
    incompats: &mut mem::incompats::Incompats,
) -> Result<(), DecodeError> {
    for row in block.into_inner() {
        let Some(incompat) = incompats
            .incompat_map
            .get_mut(&id::<IncompatId>(row.incompat_id))
        else {
            return Err(DecodeError::DanglingReference {
                block: BlockName::IncompatLevels.as_str(),
                row: RowKey::Id(row.incompat_id),
                referenced: IdKind::Incompat,
                id: row.incompat_id,
            });
        };
        incompat.level = incompat_level(row.level);
    }

    Ok(())
}

fn reconstruct_incompat_overrides(
    block: format::incompat_overrides::IncompatOverrides,
    incompats: &mut mem::incompats::Incompats,
    periods: &mem::periods::Periods,
    students: &mem::students::Students,
    assignments: &mem::assignments::Assignments,
) -> Result<(), DecodeError> {
    let mut overrides = BTreeMap::new();
    for row in block.into_inner() {
        let row_key = RowKey::PeriodStudentIncompat {
            period_id: row.period_id,
            student_id: row.student_id,
            incompat_id: row.incompat_id,
        };
        let period_id = id::<PeriodId>(row.period_id);
        if periods.find_period_position(period_id).is_none() {
            return Err(DecodeError::DanglingReference {
                block: BlockName::IncompatOverrides.as_str(),
                row: row_key,
                referenced: IdKind::Period,
                id: row.period_id,
            });
        }
        let student_id = id::<StudentId>(row.student_id);
        if students.student_map.get(&student_id).is_none() {
            return Err(DecodeError::DanglingReference {
                block: BlockName::IncompatOverrides.as_str(),
                row: row_key,
                referenced: IdKind::Student,
                id: row.student_id,
            });
        }
        let incompat_id = id::<IncompatId>(row.incompat_id);
        let Some(incompat) = incompats.incompat_map.get(&incompat_id) else {
            return Err(DecodeError::DanglingReference {
                block: BlockName::IncompatOverrides.as_str(),
                row: row_key,
                referenced: IdKind::Incompat,
                id: row.incompat_id,
            });
        };
        // §4.20: the student must be assigned to the incompatibility's
        // subject on the period. Deliberately not coupled to the
        // incompatibility's week pattern.
        if !assignments
            .students(period_id, incompat.subject_id)
            .is_some_and(|s| s.contains(&student_id))
        {
            return Err(DecodeError::IncompatOverrideStudentNotAssigned {
                period_id: row.period_id,
                student_id: row.student_id,
                incompat_id: row.incompat_id,
            });
        }
        overrides.insert(
            (period_id, student_id, incompat_id),
            incompat_level(row.level),
        );
    }

    incompats.overrides = overrides.into();
    Ok(())
}

fn reconstruct_unified_group_lists(
    block: format::unified_group_lists::UnifiedGroupLists,
    associations: format::group_list_associations::GroupListAssociations,
    periods: &mem::periods::Periods,
    subjects: &mem::subjects::Subjects,
) -> Result<mem::group_lists::GroupLists, DecodeError> {
    let mut group_list_map = BTreeMap::new();
    for group_list in block.into_inner() {
        let group_list_id = id::<GroupListId>(group_list.id);
        let params = mem::group_lists::GroupListParameters {
            name: group_list.name,
            students_per_group: range(group_list.students_per_group),
            group_names: group_list.group_names,
        };
        group_list_map.insert(
            group_list_id,
            mem::group_lists::GroupList::from_params(params),
        );
    }

    let subjects_associations =
        reconstruct_group_list_associations(associations, periods, subjects, &group_list_map)?;

    Ok(mem::group_lists::GroupLists {
        group_list_map: group_list_map.into(),
        subjects_associations: subjects_associations.into(),
    })
}

fn reconstruct_legacy_group_lists(
    block: format::group_lists::GroupLists,
    associations: format::group_list_associations::GroupListAssociations,
    periods: &mem::periods::Periods,
    subjects: &mem::subjects::Subjects,
    students: &mem::students::Students,
) -> Result<(mem::group_lists::GroupLists, LegacyGroupListsMeta), DecodeError> {
    let mut group_list_map = BTreeMap::new();
    let mut meta = LegacyGroupListsMeta::default();
    for group_list in block.into_inner() {
        let raw_id = group_list.id;
        let group_list_id = id::<GroupListId>(raw_id);
        let group_count = group_list.group_names.len();
        // The student ids of the filling, kept raw so they can be checked
        // after the spec-2 prefilled consistency checks below (same order as
        // the pairings block: internal consistency first, then references).
        let raw_students: Vec<u64> = match &group_list.filling {
            format::group_lists::Filling::Prefilled(prefilled) => prefilled
                .groups
                .iter()
                .flat_map(|group| group.students.iter().copied())
                .collect(),
            format::group_lists::Filling::Automatic(automatic) => {
                automatic.excluded_students.iter().copied().collect()
            }
        };
        enum LegacyFilling {
            Prefilled(BTreeMap<StudentId, u32>),
            Automatic(BTreeSet<StudentId>),
        }
        let legacy_filling = match group_list.filling {
            format::group_lists::Filling::Prefilled(prefilled) => {
                if prefilled.groups.len() != group_count {
                    return Err(DecodeError::InconsistentGroupList(raw_id));
                }
                let mut placements = BTreeMap::new();
                for (group_idx, group) in prefilled.groups.into_iter().enumerate() {
                    let group_num = u32::try_from(group_idx)
                        .map_err(|_| DecodeError::InconsistentGroupList(raw_id))?;
                    for student_raw in group.students.into_inner() {
                        if placements
                            .insert(id::<StudentId>(student_raw), group_num)
                            .is_some()
                        {
                            return Err(DecodeError::InconsistentGroupList(raw_id));
                        }
                    }
                }
                LegacyFilling::Prefilled(placements)
            }
            format::group_lists::Filling::Automatic(automatic) => {
                LegacyFilling::Automatic(id_set(automatic.excluded_students))
            }
        };
        let params = mem::group_lists::GroupListParameters {
            name: group_list.name,
            students_per_group: range(group_list.students_per_group),
            group_names: group_list.group_names,
        };
        let value = mem::group_lists::GroupList::from_params(params);
        for student_raw in raw_students {
            if students
                .student_map
                .get(&id::<StudentId>(student_raw))
                .is_none()
            {
                return Err(DecodeError::DanglingReference {
                    block: BlockName::GroupLists.as_str(),
                    row: RowKey::Id(raw_id),
                    referenced: IdKind::Student,
                    id: student_raw,
                });
            }
        }
        match legacy_filling {
            LegacyFilling::Prefilled(placements) => {
                meta.prefilled_ids.insert(group_list_id);
                if !placements.is_empty() {
                    meta.prefilled_placements.insert(group_list_id, placements);
                }
            }
            LegacyFilling::Automatic(excluded) => {
                meta.automatic_excluded.insert(group_list_id, excluded);
            }
        }
        group_list_map.insert(group_list_id, value);
    }

    let subjects_associations =
        reconstruct_group_list_associations(associations, periods, subjects, &group_list_map)?;

    Ok((
        mem::group_lists::GroupLists {
            group_list_map: group_list_map.into(),
            subjects_associations: subjects_associations.into(),
        },
        meta,
    ))
}

fn reconstruct_group_list_associations(
    associations: format::group_list_associations::GroupListAssociations,
    periods: &mem::periods::Periods,
    subjects: &mem::subjects::Subjects,
    group_list_map: &BTreeMap<GroupListId, mem::group_lists::GroupList>,
) -> Result<BTreeMap<(PeriodId, SubjectId), GroupListId>, DecodeError> {
    // The associations table is sparse: one row per associated
    // `(period, subject)` (spec §4.10).
    let mut subjects_associations = BTreeMap::new();
    for row in associations.into_inner() {
        let row_key = RowKey::PeriodSubject {
            period_id: row.period_id,
            subject_id: row.subject_id,
        };
        let period_id = id::<PeriodId>(row.period_id);
        if periods.find_period_position(period_id).is_none() {
            return Err(DecodeError::DanglingReference {
                block: BlockName::GroupListAssociations.as_str(),
                row: row_key,
                referenced: IdKind::Period,
                id: row.period_id,
            });
        }
        let Some(subject) = subjects.find_subject(id::<SubjectId>(row.subject_id)) else {
            return Err(DecodeError::DanglingReference {
                block: BlockName::GroupListAssociations.as_str(),
                row: row_key,
                referenced: IdKind::Subject,
                id: row.subject_id,
            });
        };
        if !group_list_map.contains_key(&id::<GroupListId>(row.group_list_id)) {
            return Err(DecodeError::DanglingReference {
                block: BlockName::GroupListAssociations.as_str(),
                row: row_key,
                referenced: IdKind::GroupList,
                id: row.group_list_id,
            });
        }
        // §4.10's two state constraints on the association's subject, after
        // the reference checks, in the invariant sweep's declaration order:
        // interrogations first, then the period exclusion.
        if subject.parameters.interrogation_parameters.is_none() {
            return Err(DecodeError::AssociationForSubjectWithoutInterrogations {
                period_id: row.period_id,
                subject_id: row.subject_id,
            });
        }
        if subject.excluded_periods.contains(&period_id) {
            return Err(DecodeError::AssociationOnExcludedPeriod {
                period_id: row.period_id,
                subject_id: row.subject_id,
            });
        }
        subjects_associations.insert(
            (
                id::<PeriodId>(row.period_id),
                id::<SubjectId>(row.subject_id),
            ),
            id::<GroupListId>(row.group_list_id),
        );
    }

    Ok(subjects_associations)
}

fn limits(limits: format::settings::Limits) -> mem::settings::Limits {
    mem::settings::Limits {
        interrogations_per_week_min: limits.interrogations_per_week_min.map(soft_param),
        interrogations_per_week_max: limits.interrogations_per_week_max.map(soft_param),
        max_interrogations_per_day: limits.max_interrogations_per_day.map(soft_param),
    }
}

fn reconstruct_settings(
    block: format::settings::Settings,
    students: &mem::students::Students,
) -> Result<mem::settings::Settings, DecodeError> {
    let mut per_student = BTreeMap::new();
    for row in block.students.into_inner() {
        if students
            .student_map
            .get(&id::<StudentId>(row.student_id))
            .is_none()
        {
            return Err(DecodeError::DanglingReference {
                block: BlockName::Settings.as_str(),
                row: RowKey::Id(row.student_id),
                referenced: IdKind::Student,
                id: row.student_id,
            });
        }
        per_student.insert(id::<StudentId>(row.student_id), limits(row.limits));
    }
    Ok(mem::settings::Settings {
        global: limits(block.global),
        students: per_student.into(),
    })
}

fn reconstruct_pairings(
    block: format::pairings::Pairings,
    subjects: &mem::subjects::Subjects,
    periods: &mem::periods::Periods,
) -> Result<mem::pairings::Pairings, DecodeError> {
    let pairing_rule_map = block
        .into_inner()
        .into_iter()
        .map(|rule| {
            let raw_id = rule.id;
            let raw_subjects = [rule.antecedent.subject_id, rule.consequent.subject_id];
            let raw_excluded_periods: Vec<u64> = rule.excluded_periods.iter().copied().collect();
            let part = |part: format::pairings::PairingPart| mem::pairings::RulePart {
                subject_id: id(part.subject_id),
                should_have: part.should_have,
            };
            // Honest decode: a rule with both parts on one subject is a hard
            // error here rather than being caught later by layer 3.
            let value = mem::pairings::PairingRule::new(
                part(rule.antecedent),
                part(rule.consequent),
                id_set(rule.excluded_periods),
                rule.soft,
            )
            .map_err(|_| DecodeError::InconsistentPairingRule(raw_id))?;
            // Same honesty for §4.11's two subject constraints. Antecedent
            // first, then consequent, matching the scan order the `ops`
            // pairing errors publish, so both layers blame the same part of a
            // rule that is wrong on both sides.
            for raw_subject in raw_subjects {
                let Some(subject) = subjects.find_subject(id::<SubjectId>(raw_subject)) else {
                    return Err(DecodeError::DanglingReference {
                        block: BlockName::Pairings.as_str(),
                        row: RowKey::Id(raw_id),
                        referenced: IdKind::Subject,
                        id: raw_subject,
                    });
                };
                if subject.parameters.interrogation_parameters.is_none() {
                    return Err(DecodeError::PairingRuleForSubjectWithoutInterrogations {
                        rule_id: raw_id,
                        subject_id: raw_subject,
                    });
                }
            }
            for &period_raw in &raw_excluded_periods {
                if periods
                    .find_period_position(id::<PeriodId>(period_raw))
                    .is_none()
                {
                    return Err(DecodeError::DanglingReference {
                        block: BlockName::Pairings.as_str(),
                        row: RowKey::Id(raw_id),
                        referenced: IdKind::Period,
                        id: period_raw,
                    });
                }
            }
            Ok((id::<PairingRuleId>(raw_id), value))
        })
        .collect::<Result<_, DecodeError>>()?;
    Ok(mem::pairings::Pairings { pairing_rule_map })
}

fn reconstruct_slot_pairings(
    block: format::slot_pairings::SlotPairings,
    slots: &mem::slots::Slots,
    periods: &mem::periods::Periods,
) -> Result<mem::slot_pairings::SlotPairings, DecodeError> {
    let slot_pairing_rule_map = block
        .into_inner()
        .into_iter()
        .map(|rule| {
            let raw_id = rule.id;
            let raw_slots = [rule.antecedent.slot_id, rule.consequent.slot_id];
            let raw_excluded_periods: Vec<u64> = rule.excluded_periods.iter().copied().collect();
            let part =
                |part: format::slot_pairings::SlotPairingPart| mem::slot_pairings::SlotRulePart {
                    slot_id: id(part.slot_id),
                    should_have: part.should_have,
                };
            // Honest decode: a rule with both parts on one slot is a hard
            // error here rather than being caught later by layer 3.
            let value = mem::slot_pairings::SlotPairingRule::new(
                part(rule.antecedent),
                part(rule.consequent),
                id_set(rule.excluded_periods),
                rule.soft,
            )
            .map_err(|_| DecodeError::InconsistentSlotPairingRule(raw_id))?;
            // §4.12's reference checks, after the internal seal like the
            // pairings block: antecedent first, then consequent, then the
            // excluded periods (spec field order).
            for raw_slot in raw_slots {
                if slots.find_slot(id::<SlotId>(raw_slot)).is_none() {
                    return Err(DecodeError::DanglingReference {
                        block: BlockName::SlotPairings.as_str(),
                        row: RowKey::Id(raw_id),
                        referenced: IdKind::Slot,
                        id: raw_slot,
                    });
                }
            }
            for &period_raw in &raw_excluded_periods {
                if periods
                    .find_period_position(id::<PeriodId>(period_raw))
                    .is_none()
                {
                    return Err(DecodeError::DanglingReference {
                        block: BlockName::SlotPairings.as_str(),
                        row: RowKey::Id(raw_id),
                        referenced: IdKind::Period,
                        id: period_raw,
                    });
                }
            }
            // §4.12: both slots belong to the same subject. After the
            // reference checks, so both lookups are known to succeed.
            let [antecedent_raw, consequent_raw] = raw_slots;
            let antecedent_slot = slots
                .find_slot(id::<SlotId>(antecedent_raw))
                .expect("existence checked above");
            let consequent_slot = slots
                .find_slot(id::<SlotId>(consequent_raw))
                .expect("existence checked above");
            if antecedent_slot.subject_id != consequent_slot.subject_id {
                return Err(DecodeError::SlotPairingAcrossSubjects {
                    rule_id: raw_id,
                    antecedent_slot_id: antecedent_raw,
                    consequent_slot_id: consequent_raw,
                });
            }
            Ok((id::<SlotPairingRuleId>(raw_id), value))
        })
        .collect::<Result<_, DecodeError>>()?;
    Ok(mem::slot_pairings::SlotPairings {
        slot_pairing_rule_map,
    })
}

fn balancing_options(options: format::balancing::Options) -> mem::balancing::BalancingOptions {
    mem::balancing::BalancingOptions {
        teacher_rotation: options.teacher_rotation.map(soft_flag),
        slot_rotation: options.slot_rotation.map(soft_flag),
        avoid_twice_in_a_row: options.avoid_twice_in_a_row.map(soft_flag),
        year_teacher_rotation: options.year_teacher_rotation,
        period_teacher_rotation: options.period_teacher_rotation,
    }
}

fn reconstruct_balancing(
    block: format::balancing::Balancing,
    subjects: &mem::subjects::Subjects,
) -> Result<mem::balancing::Balancing, DecodeError> {
    let mut per_subject = BTreeMap::new();
    for row in block.subjects.into_inner() {
        let Some(subject) = subjects.find_subject(id::<SubjectId>(row.subject_id)) else {
            return Err(DecodeError::DanglingReference {
                block: BlockName::Balancing.as_str(),
                row: RowKey::Id(row.subject_id),
                referenced: IdKind::Subject,
                id: row.subject_id,
            });
        };
        // §4.14: a balancing override names a subject with interrogations.
        if subject.parameters.interrogation_parameters.is_none() {
            return Err(DecodeError::BalancingForSubjectWithoutInterrogations {
                subject_id: row.subject_id,
            });
        }
        per_subject.insert(
            id::<SubjectId>(row.subject_id),
            balancing_options(row.options),
        );
    }
    Ok(mem::balancing::Balancing {
        global: balancing_options(block.global),
        subjects: per_subject.into(),
    })
}

fn reconstruct_colloscope(
    block: format::colloscope::Colloscope,
    params: &mem::colloscope_params::Parameters,
    legacy_meta: &LegacyGroupListsMeta,
) -> Result<mem::colloscopes::Colloscope, DecodeError> {
    let interrogations = block.interrogations.into_inner();
    let filled_group_lists = block.group_lists;
    // The whole key structure is derived (spec §4.15): rows are placed
    // through the sparse colloscope surface, whose canonical form drops
    // empty cells. The trust-boundary checks that the dense skeleton used
    // to embody are re-expressed against the parameters — `find_slot` and
    // `is_interrogation_possible`, which by contract reproduce the dense
    // "cell is `Some`" rule exactly — and against the group-list params.
    let mut colloscope = mem::colloscopes::Colloscope::default();

    for row in interrogations {
        let week_id = id::<WeekId>(row.week_id);
        if params.weeks.find_week(week_id).is_none() {
            return Err(DecodeError::UnknownWeekInColloscope {
                week_id: row.week_id,
            });
        }

        let slot_id = id::<SlotId>(row.slot_id);
        let Some(slot) = params.slots.find_slot(slot_id) else {
            return Err(DecodeError::UnknownSlotInColloscope(row.slot_id));
        };

        if !params.is_interrogation_possible(slot_id, week_id) {
            // The slot's subject does not run on the week's period, or the
            // week is inactive for the slot's pattern: the cell does not
            // exist (mirrors the old dense "slot absent from the period" and
            // "cell is `None`" rejections, folded into one predicate).
            return Err(DecodeError::InvalidInterrogationCell {
                slot_id: row.slot_id,
                week_id: row.week_id,
            });
        }

        // §4.15: every assigned group number is within the bounds of the
        // group list associated at (the week's period, the slot's subject);
        // no association there means no group number is valid. The smallest
        // offending number is reported (the set iterates ascending).
        let (period_id, _pos) = params
            .weeks
            .week_position(week_id)
            .expect("cell existence checked above");
        let group_count: u32 = match params
            .group_lists
            .subjects_associations
            .get(&(period_id, slot.subject_id))
        {
            None => 0,
            Some(group_list_id) => params
                .group_lists
                .group_list_map
                .get(group_list_id)
                .expect("association target existence checked in reconstruct_group_lists")
                .params()
                .group_names
                .len() as u32,
        };
        let assigned_groups: BTreeSet<u32> = row.assigned_groups.into_inner().into_iter().collect();
        if let Some(&group) = assigned_groups.iter().find(|&&group| group >= group_count) {
            return Err(DecodeError::InterrogationGroupOutOfBounds {
                slot_id: row.slot_id,
                week_id: row.week_id,
                group,
                group_count,
            });
        }
        if !assigned_groups.is_empty() {
            colloscope.set_interrogation(slot_id, week_id, assigned_groups);
        }
    }

    for row in filled_group_lists.into_inner() {
        let group_list_id = id::<GroupListId>(row.group_list_id);
        let Some(group_list) = params.group_lists.group_list_map.get(&group_list_id) else {
            return Err(DecodeError::InvalidColloscopeGroupList(row.group_list_id));
        };
        if legacy_meta.prefilled_ids.contains(&group_list_id) {
            // In spec 2, a prefilled list's composition lives in the GroupLists block.
            return Err(DecodeError::InvalidColloscopeGroupList(row.group_list_id));
        }
        let excluded_students = legacy_meta.automatic_excluded.get(&group_list_id);
        let group_count = group_list.params().group_names.len() as u32;
        let mut placements: BTreeMap<StudentId, u32> = BTreeMap::new();
        for placement in row.students.into_inner() {
            let student_id = id::<StudentId>(placement.student_id);
            if params.students.student_map.get(&student_id).is_none() {
                return Err(DecodeError::DanglingReference {
                    block: BlockName::Colloscope.as_str(),
                    row: RowKey::Id(row.group_list_id),
                    referenced: IdKind::Student,
                    id: placement.student_id,
                });
            }
            // Spec 2 §4.15: for legacy automatic group lists, a placed student
            // cannot be in the list's excluded_students set.
            if excluded_students.is_some_and(|excl| excl.contains(&student_id)) {
                return Err(DecodeError::ColloscopeStudentExcluded {
                    group_list_id: row.group_list_id,
                    student_id: placement.student_id,
                });
            }
            if placement.group >= group_count {
                return Err(DecodeError::ColloscopeStudentGroupOutOfBounds {
                    group_list_id: row.group_list_id,
                    student_id: placement.student_id,
                    group: placement.group,
                    group_count,
                });
            }
            placements.insert(student_id, placement.group);
        }
        if !placements.is_empty() {
            colloscope.set_group_list(group_list_id, placements);
        }
    }

    for (group_list_id, placements) in &legacy_meta.prefilled_placements {
        colloscope.set_group_list(*group_list_id, placements.clone());
    }

    Ok(colloscope)
}

fn color(color: format::scalars::Color) -> mem::display_config::Color {
    mem::display_config::Color {
        red: color.red,
        green: color.green,
        blue: color.blue,
    }
}

fn orientation(
    orientation: format::export_config::Orientation,
) -> mem::export_config::PageOrientation {
    match orientation {
        format::export_config::Orientation::Portrait => {
            mem::export_config::PageOrientation::Portrait
        }
        format::export_config::Orientation::Landscape => {
            mem::export_config::PageOrientation::Landscape
        }
    }
}

fn per_student_groups_config(
    config: format::export_config::PerStudentGroupsConfig,
) -> mem::export_config::PerStudentGroupsConfig {
    mem::export_config::PerStudentGroupsConfig {
        sheet_name: config.sheet_name,
        orientation: config.orientation.map(orientation),
        show_emails: config.show_emails,
        show_tel: config.show_tel,
    }
}

fn teacher_name_format(
    format: format::export_settings::TeacherNameFormat,
) -> mem::export_config::TeacherNameFormat {
    match format {
        format::export_settings::TeacherNameFormat::SurnameOnly => {
            mem::export_config::TeacherNameFormat::SurnameOnly
        }
        format::export_settings::TeacherNameFormat::FirstnameOnly => {
            mem::export_config::TeacherNameFormat::FirstnameOnly
        }
        format::export_settings::TeacherNameFormat::SurnameFirstname => {
            mem::export_config::TeacherNameFormat::SurnameFirstname
        }
        format::export_settings::TeacherNameFormat::FirstnameSurname => {
            mem::export_config::TeacherNameFormat::FirstnameSurname
        }
        format::export_settings::TeacherNameFormat::InitialSurname => {
            mem::export_config::TeacherNameFormat::InitialSurname
        }
    }
}

fn student_name_format(
    format: format::export_settings::StudentNameFormat,
) -> mem::export_config::StudentNameFormat {
    match format {
        format::export_settings::StudentNameFormat::SurnameAndFirstname => {
            mem::export_config::StudentNameFormat::SurnameAndFirstname
        }
        format::export_settings::StudentNameFormat::SurnameOnly => {
            mem::export_config::StudentNameFormat::SurnameOnly
        }
        format::export_settings::StudentNameFormat::FirstnameOnly => {
            mem::export_config::StudentNameFormat::FirstnameOnly
        }
    }
}

fn reconstruct_export_settings(
    block: format::export_settings::ExportSettings,
) -> mem::export_config::ExportConfig {
    mem::export_config::ExportConfig {
        global: mem::export_config::GlobalConfig {
            teacher_name_format: teacher_name_format(block.global.teacher_name_format),
            student_name_format: student_name_format(block.global.student_name_format),
        },
        colloscope_enabled: block.colloscope_enabled,
        all_groups_enabled: block.all_groups_enabled,
        per_group_list_enabled: block.per_group_list_enabled,
        colloscope_config: mem::export_config::ColloscopeConfig {
            sheet_name: block.colloscope_config.sheet_name,
            extra_info_column_enabled: block.colloscope_config.extra_info_column_enabled,
            extra_info_column_name: block.colloscope_config.extra_info_column_name,
            teacher_email_enabled: block.colloscope_config.teacher_email_enabled,
            teacher_email: block.colloscope_config.teacher_email,
            teacher_tel_enabled: block.colloscope_config.teacher_tel_enabled,
            teacher_tel: block.colloscope_config.teacher_tel,
            orientation: orientation(block.colloscope_config.orientation),
            display_periods: block.colloscope_config.display_periods,
            display_week_dates: block.colloscope_config.display_week_dates,
            display_annotations: block.colloscope_config.display_annotations,
        },
        all_groups_config: per_student_groups_config(block.all_groups_config),
        per_group_list_config: mem::export_config::PerGroupListConfig {
            orientation: orientation(block.per_group_list_config.orientation),
            show_emails: block.per_group_list_config.show_emails,
            show_tel: block.per_group_list_config.show_tel,
            center_vertically: block.per_group_list_config.center_vertically,
        },
    }
}

fn migrate_legacy_export_config(
    legacy: format::export_config::ExportConfig,
    params: &mem::colloscope_params::Parameters,
    caveats: &mut BTreeSet<Caveat>,
) -> (
    mem::display_config::DisplayConfig,
    mem::export_config::ExportConfig,
) {
    let default_palette = mem::display_config::DisplayPalette::default();
    let palette = mem::display_config::DisplayPalette {
        background_color: color(legacy.global.background_color),
        stripes_color_enabled: legacy.global.stripes_color_enabled,
        stripes_color: color(legacy.global.stripes_color),
        no_interrogation_color: color(legacy.colloscope_config.no_interrogation_color),
        annotation_color_enabled: legacy.colloscope_config.annotation_color_enabled,
        annotation_color: color(legacy.colloscope_config.annotation_color),
        incompat_violation_color_enabled: default_palette.incompat_violation_color_enabled,
        incompat_violation_color: default_palette.incompat_violation_color,
    };

    let extra_colors: BTreeMap<String, mem::display_config::Color> = legacy
        .colloscope_config
        .extra_colors
        .into_inner()
        .into_iter()
        .map(|extra| (extra.name, color(extra.color)))
        .collect();

    let mut week_colors = BTreeMap::new();
    for (_period_id, week_id, week) in params.walk_weeks() {
        if let Some(annotation) = &week.annotation
            && let Some(&week_color) = extra_colors.get(annotation.as_str())
        {
            week_colors.insert(week_id, week_color);
        }
    }

    let display_config = mem::display_config::DisplayConfig {
        palette,
        week_colors: week_colors.into(),
        slot_orientations: Default::default(),
    };

    let (all_groups_enabled, all_groups_config) =
        if !legacy.prefilled_groups_enabled && !legacy.automatic_groups_enabled {
            (
                legacy.all_groups_enabled,
                per_student_groups_config(legacy.all_groups_config),
            )
        } else {
            caveats.insert(Caveat::LegacyDataIgnored(
                LegacyDataIgnored::SplitGroupExportSheets,
            ));
            let chosen = if legacy.all_groups_enabled {
                legacy.all_groups_config
            } else if legacy.prefilled_groups_enabled {
                legacy.prefilled_groups_config
            } else {
                legacy.automatic_groups_config
            };
            (true, per_student_groups_config(chosen))
        };

    let export_config = mem::export_config::ExportConfig {
        global: mem::export_config::GlobalConfig {
            teacher_name_format: mem::export_config::TeacherNameFormat::SurnameOnly,
            student_name_format: mem::export_config::StudentNameFormat::SurnameAndFirstname,
        },
        colloscope_enabled: legacy.colloscope_enabled,
        all_groups_enabled,
        per_group_list_enabled: legacy.per_group_list_enabled,
        colloscope_config: mem::export_config::ColloscopeConfig {
            sheet_name: legacy.colloscope_config.sheet_name,
            extra_info_column_enabled: legacy.colloscope_config.extra_info_column_enabled,
            extra_info_column_name: legacy.colloscope_config.extra_info_column_name,
            teacher_email_enabled: legacy.colloscope_config.teacher_email_enabled,
            teacher_email: legacy.colloscope_config.teacher_email,
            teacher_tel_enabled: legacy.colloscope_config.teacher_tel_enabled,
            teacher_tel: legacy.colloscope_config.teacher_tel,
            orientation: orientation(legacy.colloscope_config.orientation),
            display_periods: true,
            display_week_dates: legacy.colloscope_config.display_week_dates,
            display_annotations: legacy.colloscope_config.display_annotations,
        },
        all_groups_config,
        per_group_list_config: mem::export_config::PerGroupListConfig {
            orientation: orientation(legacy.per_group_list_config.orientation),
            show_emails: legacy.per_group_list_config.show_emails,
            show_tel: legacy.per_group_list_config.show_tel,
            center_vertically: legacy.per_group_list_config.center_vertically,
        },
    };

    (display_config, export_config)
}
