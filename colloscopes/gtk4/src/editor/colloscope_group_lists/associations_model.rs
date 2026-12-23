use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::display_config::DisplayConfig;
use collomatique_state_colloscopes::group_lists::GroupListParameters;
use collomatique_state_colloscopes::{GroupListId, PeriodId, SubjectId};

use crate::editor::colloscope::Rgb;

use super::overview_model::OverviewPalette;

/// Option displayed in the group-list picker popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssociationGroupListOption {
    pub group_list_id: GroupListId,
    pub name: String,
    pub compact_info: String,
}

/// Visual state of a single `(subject, period)` cell in the associations matrix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AssociationCellState {
    /// Subject is excluded on this period.
    Inactive,
    /// Subject is active on this period and currently has no associated group list.
    Unassigned,
    /// Subject is active on this period and associated with a group list.
    Assigned {
        group_list_id: GroupListId,
        name: String,
    },
}

impl AssociationCellState {
    pub fn is_clickable(&self) -> bool {
        !matches!(self, Self::Inactive)
    }

    pub fn assigned_group_list(&self) -> Option<GroupListId> {
        match self {
            Self::Assigned { group_list_id, .. } => Some(*group_list_id),
            Self::Inactive | Self::Unassigned => None,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Assigned { name, .. } => name,
            Self::Unassigned => "Aucune",
            Self::Inactive => "",
        }
    }

    pub fn tooltip(&self, subject_name: &str, period: &AssociationPeriodColumn) -> String {
        let header = format!("{subject_name} · {}", period.title);
        match self {
            Self::Inactive => format!("{header}\nMatière inactive sur cette période"),
            Self::Unassigned => {
                format!(
                    "{header}\nAucune liste de groupes associée\nCliquer pour choisir une liste"
                )
            }
            Self::Assigned { name, .. } => {
                format!("{header}\nListe : {name}\nCliquer pour modifier")
            }
        }
    }
}

/// One column in the associations matrix (one period).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssociationPeriodColumn {
    pub period_id: PeriodId,
    pub index: usize,
    pub title: String,
    pub subtitle: String,
    pub full_label: String,
    pub active_subject_count: usize,
    pub associated_subject_count: usize,
    pub has_previous_period: bool,
    pub copy_previous_tooltip: String,
}

impl AssociationPeriodColumn {
    pub fn summary(&self) -> String {
        format_period_association_summary(self.active_subject_count, self.associated_subject_count)
    }

    pub fn header_tooltip(&self) -> String {
        format!(
            "{}\n{}\nCliquer pour gérer les associations de la période",
            self.full_label,
            self.summary()
        )
    }
}

/// One row in the associations matrix (one subject with interrogations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AssociationSubjectRow {
    pub subject_id: SubjectId,
    pub name: String,
    pub row_bg: Rgb,
    pub active_period_count: usize,
    pub associated_period_count: usize,
    /// `Some(val)` when every active period shares the exact same `Option<GroupListId>`
    /// (and `active_period_count > 0`); `None` when mixed or when inactive on every period.
    pub uniform_group_list: Option<Option<GroupListId>>,
    pub cells: Vec<AssociationCellState>,
}

impl AssociationSubjectRow {
    pub fn is_clickable(&self) -> bool {
        self.active_period_count > 0
    }

    pub fn summary(&self) -> String {
        format_subject_association_summary(self.active_period_count, self.associated_period_count)
    }

    pub fn header_tooltip(&self) -> String {
        if self.active_period_count == 0 {
            format!("{}\nMatière inactive sur toutes les périodes", self.name)
        } else {
            format!(
                "{}\n{}\nCliquer pour associer une liste à toutes les périodes actives",
                self.name,
                self.summary()
            )
        }
    }
}

/// Pure data snapshot powering the `Matières × Périodes` associations canvas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AssociationsModel {
    pub palette: OverviewPalette,
    pub periods: Vec<AssociationPeriodColumn>,
    pub rows: Vec<AssociationSubjectRow>,
    pub group_lists: Vec<AssociationGroupListOption>,
}

/// Format a human-readable summary of how many active subjects in a period have an association.
pub(crate) fn format_period_association_summary(
    active_subject_count: usize,
    associated_subject_count: usize,
) -> String {
    if active_subject_count == 0 {
        return String::from("Aucune matière avec colles sur cette période");
    }
    let subject_word = if active_subject_count <= 1 {
        "matière"
    } else {
        "matières"
    };
    if associated_subject_count == 0 {
        format!("Aucune matière associée ({active_subject_count} {subject_word})")
    } else if associated_subject_count == active_subject_count {
        if active_subject_count == 1 {
            String::from("1 matière associée")
        } else {
            format!("{active_subject_count} matières associées")
        }
    } else {
        let word = if associated_subject_count <= 1 {
            "matière associée"
        } else {
            "matières associées"
        };
        format!("{associated_subject_count} {word} sur {active_subject_count}")
    }
}

/// Format a human-readable summary of how many active periods for a subject have an association.
pub(crate) fn format_subject_association_summary(
    active_period_count: usize,
    associated_period_count: usize,
) -> String {
    if active_period_count == 0 {
        return String::from("Inactive sur toutes les périodes");
    }
    let period_word = if active_period_count <= 1 {
        "période active"
    } else {
        "périodes actives"
    };
    if associated_period_count == 0 {
        format!("Aucune période associée ({active_period_count} {period_word})")
    } else if associated_period_count == active_period_count {
        if active_period_count == 1 {
            String::from("1 période associée")
        } else {
            format!("{active_period_count} périodes associées")
        }
    } else {
        let word = if associated_period_count <= 1 {
            "période associée"
        } else {
            "périodes associées"
        };
        format!("{associated_period_count} {word} sur {active_period_count}")
    }
}

fn format_group_list_compact_info(gl_params: &GroupListParameters) -> String {
    let group_count = gl_params.group_names.len();
    let group_part = if group_count <= 1 {
        format!("{group_count} groupe")
    } else {
        format!("{group_count} groupes")
    };

    let start = gl_params.students_per_group.start().get();
    let end = gl_params.students_per_group.end().get();
    let size_part = if start == end {
        if start <= 1 {
            format!("{start} élève / groupe")
        } else {
            format!("{start} élèves / groupe")
        }
    } else {
        format!("{start} à {end} élèves / groupe")
    };

    format!("{group_part} · {size_part}")
}

fn format_period_subtitle(params: &Parameters, period_id: PeriodId) -> String {
    let week_count = params.weeks.week_count_for_period(period_id).unwrap_or(0);
    if week_count == 0 {
        return String::from("Vide");
    }
    let first_week_num = params
        .weeks
        .find_period_position_and_first_week(&params.periods, period_id)
        .map(|(_, first)| first)
        .unwrap_or(0);

    match &params.periods.first_week {
        Some(global_start_date) => {
            let start_date = global_start_date
                .monday()
                .checked_add_days(chrono::Days::new(7 * first_week_num as u64))
                .expect("valid period start date");
            let end_date = start_date
                .checked_add_days(chrono::Days::new(7 * week_count as u64 - 1))
                .expect("valid period end date");
            format!(
                "{} - {}",
                start_date.format("%d/%m"),
                end_date.format("%d/%m")
            )
        }
        None => {
            let start_week = first_week_num + 1;
            let end_week = first_week_num + week_count;
            if start_week == end_week {
                format!("Semaine {start_week}")
            } else {
                format!("Semaines {start_week} à {end_week}")
            }
        }
    }
}

impl AssociationsModel {
    pub fn from_document(params: &Parameters, display_config: &DisplayConfig) -> Self {
        let palette = OverviewPalette::from_display_config(display_config);

        // 1. Collect group lists sorted uniformly by (name, id).
        let mut group_lists: Vec<AssociationGroupListOption> = params
            .group_lists
            .group_list_map
            .iter()
            .map(|(gl_id, gl)| {
                let gl_params = gl.params();
                AssociationGroupListOption {
                    group_list_id: gl_id,
                    name: gl_params.name.clone(),
                    compact_info: format_group_list_compact_info(gl_params),
                }
            })
            .collect();
        group_lists.sort_by(|a, b| (&a.name, a.group_list_id).cmp(&(&b.name, b.group_list_id)));

        // 2. Collect periods in ordered_period_list order.
        let ordered_periods: Vec<PeriodId> = params.periods.ordered_period_list.keys().collect();
        let mut periods: Vec<AssociationPeriodColumn> = Vec::with_capacity(ordered_periods.len());
        let mut prev_rendered: Option<String> = None;

        for (index, &period_id) in ordered_periods.iter().enumerate() {
            let title = format!("Période {}", index + 1);
            let subtitle = format_period_subtitle(params, period_id);
            let rendered = collomatique_ui_text::rendering::render_period(
                &params.periods,
                &params.weeks,
                period_id,
            )
            .unwrap_or_else(|_| (index + 1).to_string());
            let full_label = format!("Période {rendered}");
            let has_previous_period = index > 0;
            let copy_previous_tooltip = match &prev_rendered {
                Some(prev) => format!("Copier les associations de la période {prev}"),
                None => String::from("Première période du planning"),
            };

            periods.push(AssociationPeriodColumn {
                period_id,
                index,
                title,
                subtitle,
                full_label,
                active_subject_count: 0,
                associated_subject_count: 0,
                has_previous_period,
                copy_previous_tooltip,
            });
            prev_rendered = Some(rendered);
        }

        // 3. Collect subjects with interrogations in colloscope order and build matrix rows.
        let mut rows = Vec::new();
        for (subject_id, subject) in params.subjects.ordered_subject_list.iter() {
            if subject.parameters.interrogation_parameters.is_none() {
                continue;
            }

            let row_idx = rows.len();
            let row_bg = if row_idx % 2 == 0 {
                palette.stripe
            } else {
                palette.background
            };

            let mut cells = Vec::with_capacity(periods.len());
            let mut active_period_count = 0usize;
            let mut associated_period_count = 0usize;
            let mut uniform_candidate: Option<Option<GroupListId>> = None;
            let mut is_uniform = true;

            for period_col in &mut periods {
                if subject.excluded_periods.contains(&period_col.period_id) {
                    cells.push(AssociationCellState::Inactive);
                    continue;
                }

                active_period_count += 1;
                period_col.active_subject_count += 1;

                let assigned_id = params
                    .group_lists
                    .subjects_associations
                    .get(&(period_col.period_id, subject_id))
                    .copied()
                    .filter(|gl_id| params.group_lists.group_list_map.contains(gl_id));

                match assigned_id {
                    Some(group_list_id) => {
                        associated_period_count += 1;
                        period_col.associated_subject_count += 1;
                        let name = params
                            .group_lists
                            .group_list_map
                            .get(&group_list_id)
                            .map(|gl| gl.params().name.clone())
                            .unwrap_or_default();
                        cells.push(AssociationCellState::Assigned {
                            group_list_id,
                            name,
                        });
                    }
                    None => {
                        cells.push(AssociationCellState::Unassigned);
                    }
                }

                match uniform_candidate {
                    None => uniform_candidate = Some(assigned_id),
                    Some(prev) if prev != assigned_id => is_uniform = false,
                    Some(_) => {}
                }
            }

            let uniform_group_list = if active_period_count > 0 && is_uniform {
                uniform_candidate
            } else {
                None
            };

            rows.push(AssociationSubjectRow {
                subject_id,
                name: subject.parameters.name.clone(),
                row_bg,
                active_period_count,
                associated_period_count,
                uniform_group_list,
                cells,
            });
        }

        AssociationsModel {
            palette,
            periods,
            rows,
            group_lists,
        }
    }

    pub fn find_row(&self, subject_id: SubjectId) -> Option<usize> {
        self.rows.iter().position(|r| r.subject_id == subject_id)
    }

    pub fn find_col(&self, period_id: PeriodId) -> Option<usize> {
        self.periods.iter().position(|p| p.period_id == period_id)
    }

    pub fn find_cell(&self, subject_id: SubjectId, period_id: PeriodId) -> Option<(usize, usize)> {
        let row = self.find_row(subject_id)?;
        let col = self.find_col(period_id)?;
        Some((row, col))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::num::NonZeroU32;

    use collomatique_state::InMemoryData;
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::{GroupListId, NewId, PeriodId, SubjectId};
    use collomatique_state_colloscopes::subjects::{
        Subject, SubjectInterrogationParameters, SubjectParameters,
    };
    use collomatique_state_colloscopes::weeks::WeekDesc;
    use collomatique_state_colloscopes::{
        Data, GroupListOp, NonEmptyRangeInclusive, Op, PeriodOp, SubjectOp, WeekOp,
    };
    use collomatique_time::WeekStart;

    use super::*;

    fn apply(data: &mut Data, op: Op) -> Option<NewId> {
        let (annotated, new_id) = data.annotate(op);
        data.apply(&annotated)
            .unwrap_or_else(|e| panic!("test setup op failed: {e}"));
        new_id
    }

    fn add_period_after(data: &mut Data, after: Option<PeriodId>) -> PeriodId {
        let op = match after {
            None => PeriodOp::AddFront,
            Some(prev) => PeriodOp::AddAfter(prev),
        };
        match apply(data, Op::Period(op)) {
            Some(NewId::PeriodId(id)) => id,
            other => panic!("expected PeriodId, got {other:?}"),
        }
    }

    fn add_weeks(data: &mut Data, period_id: PeriodId, count: usize) {
        let mut last = None;
        for _ in 0..count {
            let op = match last {
                None => WeekOp::AddFront(period_id, WeekDesc::default()),
                Some(prev) => WeekOp::AddAfter(prev, WeekDesc::default()),
            };
            match apply(data, Op::Week(op)) {
                Some(NewId::WeekId(id)) => last = Some(id),
                other => panic!("expected WeekId, got {other:?}"),
            }
        }
    }

    fn add_subject(
        data: &mut Data,
        after: Option<SubjectId>,
        name: &str,
        with_interrogations: bool,
        excluded_periods: BTreeSet<PeriodId>,
    ) -> SubjectId {
        match apply(
            data,
            Op::Subject(SubjectOp::AddAfter(
                after,
                Subject {
                    parameters: SubjectParameters {
                        name: name.into(),
                        interrogation_parameters: with_interrogations
                            .then(SubjectInterrogationParameters::default),
                    },
                    excluded_periods,
                    week_pattern: None,
                },
            )),
        ) {
            Some(NewId::SubjectId(id)) => id,
            other => panic!("expected SubjectId, got {other:?}"),
        }
    }

    fn add_group_list(
        data: &mut Data,
        name: &str,
        group_count: usize,
        min_students: u32,
        max_students: u32,
    ) -> GroupListId {
        match apply(
            data,
            Op::GroupList(GroupListOp::Add(GroupList::from_params(
                GroupListParameters {
                    name: name.into(),
                    group_names: vec![None; group_count],
                    students_per_group: NonEmptyRangeInclusive::new(
                        NonZeroU32::new(min_students).unwrap()
                            ..=NonZeroU32::new(max_students).unwrap(),
                    )
                    .unwrap(),
                },
            ))),
        ) {
            Some(NewId::GroupListId(id)) => id,
            other => panic!("expected GroupListId, got {other:?}"),
        }
    }

    #[test]
    fn empty_document_produces_empty_model() {
        let data = Data::new();
        let inner = data.get_inner_data();
        let model = AssociationsModel::from_document(&inner.params, &inner.display_config);

        assert!(model.periods.is_empty());
        assert!(model.rows.is_empty());
        assert!(model.group_lists.is_empty());
    }

    #[test]
    fn builds_matrix_with_inactive_assigned_unassigned_uniform_and_counts() {
        let mut data = Data::new();
        let p1 = add_period_after(&mut data, None);
        let p2 = add_period_after(&mut data, Some(p1));
        let p3 = add_period_after(&mut data, Some(p2));
        add_weeks(&mut data, p1, 3);
        add_weeks(&mut data, p2, 1);
        // p3 has 0 weeks ("Vide").

        // Subjects in explicit colloscope order: Maths, EPS (no colles -> filtered out),
        // Physique (excluded on p2), Chimie (all unassigned), Anglais (excluded everywhere).
        let s_maths = add_subject(&mut data, None, "Maths", true, BTreeSet::new());
        let _s_eps = add_subject(&mut data, Some(s_maths), "EPS", false, BTreeSet::new());
        let s_phys = add_subject(
            &mut data,
            Some(s_maths),
            "Physique",
            true,
            BTreeSet::from([p2]),
        );
        let s_chimie = add_subject(&mut data, Some(s_phys), "Chimie", true, BTreeSet::new());
        let s_anglais = add_subject(
            &mut data,
            Some(s_chimie),
            "Anglais",
            true,
            BTreeSet::from([p1, p2, p3]),
        );

        let gl_z = add_group_list(&mut data, "Z Liste", 1, 1, 1);
        let gl_a = add_group_list(&mut data, "A Liste", 12, 3, 3);
        let gl_m = add_group_list(&mut data, "M Liste", 4, 2, 3);

        // Maths: p1 -> gl_a, p2 -> gl_m, p3 -> unassigned (mixed -> uniform None).
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, s_maths, Some(gl_a))),
        );
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p2, s_maths, Some(gl_m))),
        );

        // Physique: p1 -> gl_a, p2 -> excluded, p3 -> gl_a (uniform Some(Some(gl_a))).
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p1, s_phys, Some(gl_a))),
        );
        apply(
            &mut data,
            Op::GroupList(GroupListOp::AssignToSubject(p3, s_phys, Some(gl_a))),
        );

        // Chimie: all active periods unassigned (uniform Some(None)).
        // Anglais: inactive everywhere (uniform None).

        let inner = data.get_inner_data();
        let model = AssociationsModel::from_document(&inner.params, &inner.display_config);

        // Group lists sorted by (name, id) with compact_info.
        assert_eq!(model.group_lists.len(), 3);
        assert_eq!(model.group_lists[0].group_list_id, gl_a);
        assert_eq!(
            model.group_lists[0].compact_info,
            "12 groupes · 3 élèves / groupe"
        );
        assert_eq!(model.group_lists[1].group_list_id, gl_m);
        assert_eq!(
            model.group_lists[1].compact_info,
            "4 groupes · 2 à 3 élèves / groupe"
        );
        assert_eq!(model.group_lists[2].group_list_id, gl_z);
        assert_eq!(
            model.group_lists[2].compact_info,
            "1 groupe · 1 élève / groupe"
        );

        // Periods preserve order and compute subtitles & counts.
        assert_eq!(model.periods.len(), 3);
        assert_eq!(model.periods[0].period_id, p1);
        assert_eq!(model.periods[0].title, "Période 1");
        assert_eq!(model.periods[0].subtitle, "Semaines 1 à 3");
        assert!(!model.periods[0].has_previous_period);
        assert_eq!(
            model.periods[0].copy_previous_tooltip,
            "Première période du planning"
        );
        assert_eq!(model.periods[0].active_subject_count, 3);
        assert_eq!(model.periods[0].associated_subject_count, 2);

        assert_eq!(model.periods[1].period_id, p2);
        assert_eq!(model.periods[1].title, "Période 2");
        assert_eq!(model.periods[1].subtitle, "Semaine 4");
        assert!(model.periods[1].has_previous_period);
        assert!(model.periods[1].copy_previous_tooltip.contains("1"));
        assert_eq!(model.periods[1].active_subject_count, 2);
        assert_eq!(model.periods[1].associated_subject_count, 1);

        assert_eq!(model.periods[2].period_id, p3);
        assert_eq!(model.periods[2].title, "Période 3");
        assert_eq!(model.periods[2].subtitle, "Vide");
        assert!(model.periods[2].has_previous_period);
        assert_eq!(model.periods[2].active_subject_count, 3);
        assert_eq!(model.periods[2].associated_subject_count, 1);

        // Rows preserve colloscope order and exclude subjects without interrogations.
        let row_ids: Vec<SubjectId> = model.rows.iter().map(|r| r.subject_id).collect();
        assert_eq!(row_ids, vec![s_maths, s_phys, s_chimie, s_anglais]);

        // Maths: mixed
        assert_eq!(model.rows[0].active_period_count, 3);
        assert_eq!(model.rows[0].associated_period_count, 2);
        assert_eq!(model.rows[0].uniform_group_list, None);
        assert_eq!(
            model.rows[0].cells,
            vec![
                AssociationCellState::Assigned {
                    group_list_id: gl_a,
                    name: "A Liste".into(),
                },
                AssociationCellState::Assigned {
                    group_list_id: gl_m,
                    name: "M Liste".into(),
                },
                AssociationCellState::Unassigned,
            ]
        );

        // Physique: uniform Some(Some(gl_a)) despite p2 inactive
        assert_eq!(model.rows[1].active_period_count, 2);
        assert_eq!(model.rows[1].associated_period_count, 2);
        assert_eq!(model.rows[1].uniform_group_list, Some(Some(gl_a)));
        assert_eq!(model.rows[1].cells[1], AssociationCellState::Inactive);
        assert!(!model.rows[1].cells[1].is_clickable());

        // Chimie: all active periods unassigned -> uniform Some(None)
        assert_eq!(model.rows[2].active_period_count, 3);
        assert_eq!(model.rows[2].associated_period_count, 0);
        assert_eq!(model.rows[2].uniform_group_list, Some(None));

        // Anglais: inactive everywhere -> uniform None, not clickable
        assert_eq!(model.rows[3].active_period_count, 0);
        assert_eq!(model.rows[3].associated_period_count, 0);
        assert_eq!(model.rows[3].uniform_group_list, None);
        assert!(!model.rows[3].is_clickable());

        // Lookups
        assert_eq!(model.find_cell(s_phys, p2), Some((1, 1)));
    }

    #[test]
    fn period_subtitles_use_dates_when_first_week_is_set() {
        let mut data = Data::new();
        let first_week = WeekStart::new(chrono::NaiveDate::from_ymd_opt(2025, 9, 1).unwrap())
            .expect("2025-09-01 is a Monday");
        apply(
            &mut data,
            Op::Period(PeriodOp::ChangeStartDate(Some(first_week))),
        );
        let p1 = add_period_after(&mut data, None);
        add_weeks(&mut data, p1, 2);

        let inner = data.get_inner_data();
        let model = AssociationsModel::from_document(&inner.params, &inner.display_config);

        assert_eq!(model.periods[0].subtitle, "01/09 - 14/09");
        assert!(model.periods[0].full_label.contains("01/09/2025"));
    }

    #[test]
    fn summary_formatters_cover_singular_plural_and_empty_cases() {
        assert_eq!(
            format_period_association_summary(0, 0),
            "Aucune matière avec colles sur cette période"
        );
        assert_eq!(
            format_period_association_summary(1, 0),
            "Aucune matière associée (1 matière)"
        );
        assert_eq!(
            format_period_association_summary(4, 0),
            "Aucune matière associée (4 matières)"
        );
        assert_eq!(
            format_period_association_summary(1, 1),
            "1 matière associée"
        );
        assert_eq!(
            format_period_association_summary(4, 4),
            "4 matières associées"
        );
        assert_eq!(
            format_period_association_summary(4, 1),
            "1 matière associée sur 4"
        );
        assert_eq!(
            format_period_association_summary(4, 3),
            "3 matières associées sur 4"
        );

        assert_eq!(
            format_subject_association_summary(0, 0),
            "Inactive sur toutes les périodes"
        );
        assert_eq!(
            format_subject_association_summary(1, 0),
            "Aucune période associée (1 période active)"
        );
        assert_eq!(
            format_subject_association_summary(3, 0),
            "Aucune période associée (3 périodes actives)"
        );
        assert_eq!(
            format_subject_association_summary(1, 1),
            "1 période associée"
        );
        assert_eq!(
            format_subject_association_summary(3, 3),
            "3 périodes associées"
        );
        assert_eq!(
            format_subject_association_summary(3, 2),
            "2 périodes associées sur 3"
        );
    }
}
