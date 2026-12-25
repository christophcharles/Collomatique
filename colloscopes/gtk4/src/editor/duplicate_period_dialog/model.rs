//! Pure data model and diff calculation for the reusable period-duplication modal dialog.

use std::collections::BTreeSet;

use collomatique_state_colloscopes::PeriodId;

use crate::editor::colloscope::Rgb;

/// One period column shown in the period-duplication preview table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DuplicatePeriodColumn {
    pub period_id: PeriodId,
    pub short_title: String,
    pub subtitle: String,
    pub full_label: String,
    pub is_source: bool,
}

/// Content of a single `(row, period)` cell in the period-duplication preview table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DuplicateCell {
    /// Excluded / inactive cell (e.g. subject excluded on that period) -- never modified when duplicating.
    Inactive,
    /// Student presence on that period (`true` = present, `false` = absent).
    Presence(bool),
    /// Named value (e.g. associated group list name, or `"Aucune"` when empty).
    Text {
        /// Identity key for diff comparison (`None` when unassigned/empty).
        key: Option<String>,
        /// Human-readable label shown in the table cell.
        label: String,
        /// Whether this cell represents an empty / unassigned state.
        is_empty: bool,
    },
    /// Pre-projected summary cell whose target value after copying depends on
    /// per-period eligibility (e.g. incompatibility exceptions filtered by
    /// subject enrollment on the target period).
    Projected {
        /// Current summary label on this period (e.g. `"Aucune"`, `"Lundi Midi : souple"`, `"2 exceptions"`).
        current_label: String,
        /// Whether the current state is empty / default.
        current_is_empty: bool,
        /// Summary label that would result after copying from the source period.
        after_label: String,
        /// Whether the after state is empty / default.
        after_is_empty: bool,
        /// Whether copying from source actually modifies this cell.
        is_changed: bool,
        /// Full multiline tooltip when unchanged, on the source column, or when unselected.
        tooltip_current: String,
        /// Full multiline tooltip when selected and modified (`Avant / Après` breakdown).
        tooltip_diff: String,
    },
}

/// One row in the period-duplication preview table (a student or a subject).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DuplicatePeriodRow {
    /// Frozen left-column labels (same length as `DuplicatePeriodDialogData::row_header_titles`).
    pub labels: Vec<String>,
    /// Optional sublabel rendered under the first row-header label (e.g. students per group).
    pub sublabel: Option<String>,
    /// Full display name used in tooltips (e.g. `"Alice Adam"` or `"Maths"`).
    pub row_title: String,
    /// Optional explicit row background color (used by Associations; `None` uses theme striping).
    pub row_bg: Option<Rgb>,
    /// Whether this row is considered relevant when the optional filter checkbox is active.
    pub is_relevant: bool,
    /// One cell per period column in `DuplicatePeriodDialogData::periods`.
    pub cells: Vec<DuplicateCell>,
}

/// Diff between a target cell's current value (`before`) and the source value (`after`)
/// that would replace it when duplicating.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CellDiff<'a> {
    Presence {
        before: bool,
        after: bool,
    },
    Text {
        before_label: &'a str,
        before_empty: bool,
        after_label: &'a str,
        after_empty: bool,
    },
    StackedText {
        before_label: &'a str,
        before_empty: bool,
        after_label: &'a str,
        after_empty: bool,
    },
}

/// Pure input payload for [`super::Dialog`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DuplicatePeriodDialogData {
    pub title: String,
    pub subtitle: String,
    pub source_period_id: PeriodId,
    pub row_header_titles: Vec<String>,
    pub periods: Vec<DuplicatePeriodColumn>,
    pub rows: Vec<DuplicatePeriodRow>,
    /// Custom tooltip message for [`DuplicateCell::Inactive`] cells. When `None`,
    /// falls back to the default subject-inactivity message.
    pub inactive_tooltip: Option<String>,
    /// Optional label for a row-filter checkbox in the dialog header that restricts
    /// visible rows to those with `DuplicatePeriodRow::is_relevant == true`.
    pub filter_relevant_label: Option<String>,
}

impl DuplicatePeriodDialogData {
    /// Index of the source period column, if present.
    pub fn source_col_idx(&self) -> Option<usize> {
        self.periods
            .iter()
            .position(|p| p.period_id == self.source_period_id)
    }

    /// All selectable (non-source) target period IDs.
    pub fn target_period_ids(&self) -> BTreeSet<PeriodId> {
        self.periods
            .iter()
            .filter(|p| !p.is_source && p.period_id != self.source_period_id)
            .map(|p| p.period_id)
            .collect()
    }

    /// Number of selectable (non-source) target periods.
    pub fn target_count(&self) -> usize {
        self.periods
            .iter()
            .filter(|p| !p.is_source && p.period_id != self.source_period_id)
            .count()
    }

    /// Whether `period_id` is a valid selectable target period (present and not the source).
    pub fn is_selectable_target(&self, period_id: PeriodId) -> bool {
        self.periods.iter().any(|p| {
            p.period_id == period_id && !p.is_source && p.period_id != self.source_period_id
        })
    }

    /// Toggle `period_id` in `selected` if it is a valid non-source target period.
    /// Returns `true` if `selected` was modified.
    pub fn toggle_target(&self, selected: &mut BTreeSet<PeriodId>, period_id: PeriodId) -> bool {
        if !self.is_selectable_target(period_id) {
            return false;
        }
        if !selected.remove(&period_id) {
            selected.insert(period_id);
        }
        true
    }

    /// Select all non-source target periods. Returns `true` if `selected` changed.
    pub fn select_all_targets(&self, selected: &mut BTreeSet<PeriodId>) -> bool {
        let all = self.target_period_ids();
        if *selected == all {
            return false;
        }
        *selected = all;
        true
    }

    /// Deselect all target periods. Returns `true` if `selected` changed.
    pub fn deselect_all_targets(selected: &mut BTreeSet<PeriodId>) -> bool {
        if selected.is_empty() {
            return false;
        }
        selected.clear();
        true
    }

    /// Whether every selectable target period is currently selected.
    pub fn all_targets_selected(&self, selected: &BTreeSet<PeriodId>) -> bool {
        let target_count = self.target_count();
        target_count > 0 && selected.len() == target_count && self.target_period_ids() == *selected
    }

    /// Number of rows marked as relevant (used by the optional row-filter checkbox).
    pub fn relevant_row_count(&self) -> usize {
        self.rows.iter().filter(|r| r.is_relevant).count()
    }

    /// Indices into `self.rows` that should be displayed for the given filter state.
    pub fn visible_row_indices(&self, filter_relevant: bool) -> Vec<usize> {
        if !filter_relevant {
            (0..self.rows.len()).collect()
        } else {
            self.rows
                .iter()
                .enumerate()
                .filter_map(|(idx, row)| row.is_relevant.then_some(idx))
                .collect()
        }
    }

    /// Compute the diff for `(row_idx, target_col_idx)` given the currently selected targets.
    ///
    /// Returns `None` when:
    /// - `target_col_idx` is the source column or not currently selected,
    /// - either the source cell or the target cell is [`DuplicateCell::Inactive`],
    /// - both cells already have the same value.
    pub fn cell_diff(
        &self,
        row_idx: usize,
        target_col_idx: usize,
        selected_targets: &BTreeSet<PeriodId>,
    ) -> Option<CellDiff<'_>> {
        let target_period = self.periods.get(target_col_idx)?;
        if !selected_targets.contains(&target_period.period_id) {
            return None;
        }
        self.potential_cell_diff(row_idx, target_col_idx)
    }

    /// Compute the potential diff between `source` and `target_col_idx` regardless of whether
    /// `target_col_idx` is currently selected. Used to pre-measure stable column widths.
    pub fn potential_cell_diff(
        &self,
        row_idx: usize,
        target_col_idx: usize,
    ) -> Option<CellDiff<'_>> {
        let target_period = self.periods.get(target_col_idx)?;
        if target_period.is_source || target_period.period_id == self.source_period_id {
            return None;
        }
        let source_col_idx = self.source_col_idx()?;
        let row = self.rows.get(row_idx)?;
        let src = row.cells.get(source_col_idx)?;
        let dst = row.cells.get(target_col_idx)?;

        if let DuplicateCell::Projected {
            current_label,
            current_is_empty,
            after_label,
            after_is_empty,
            is_changed,
            ..
        } = dst
        {
            return (*is_changed).then_some(CellDiff::StackedText {
                before_label: current_label.as_str(),
                before_empty: *current_is_empty,
                after_label: after_label.as_str(),
                after_empty: *after_is_empty,
            });
        }

        match (src, dst) {
            (DuplicateCell::Inactive, _) | (_, DuplicateCell::Inactive) => None,
            (DuplicateCell::Presence(src_present), DuplicateCell::Presence(dst_present)) => {
                (src_present != dst_present).then_some(CellDiff::Presence {
                    before: *dst_present,
                    after: *src_present,
                })
            }
            (
                DuplicateCell::Text {
                    key: k_src,
                    label: l_src,
                    is_empty: e_src,
                },
                DuplicateCell::Text {
                    key: k_dst,
                    label: l_dst,
                    is_empty: e_dst,
                },
            ) => (k_src != k_dst).then_some(CellDiff::Text {
                before_label: l_dst.as_str(),
                before_empty: *e_dst,
                after_label: l_src.as_str(),
                after_empty: *e_src,
            }),
            _ => None,
        }
    }

    /// Returns `true` when `target_col_idx` is a selected target, the target cell is active,
    /// and the source cell is [`DuplicateCell::Inactive`] (so the target cell will stay unchanged).
    pub fn is_source_inactive_for_active_target(
        &self,
        row_idx: usize,
        target_col_idx: usize,
        selected_targets: &BTreeSet<PeriodId>,
    ) -> bool {
        let Some(target_period) = self.periods.get(target_col_idx) else {
            return false;
        };
        if target_period.is_source
            || target_period.period_id == self.source_period_id
            || !selected_targets.contains(&target_period.period_id)
        {
            return false;
        }
        let Some(source_col_idx) = self.source_col_idx() else {
            return false;
        };
        let Some(row) = self.rows.get(row_idx) else {
            return false;
        };
        matches!(row.cells.get(source_col_idx), Some(DuplicateCell::Inactive))
            && matches!(
                row.cells.get(target_col_idx),
                Some(DuplicateCell::Presence(_) | DuplicateCell::Text { .. })
            )
    }

    /// Total number of cells that will change across all currently selected target periods.
    pub fn count_modifications(&self, selected_targets: &BTreeSet<PeriodId>) -> usize {
        let mut count = 0;
        for col_idx in 0..self.periods.len() {
            let period = &self.periods[col_idx];
            if period.is_source || !selected_targets.contains(&period.period_id) {
                continue;
            }
            for row_idx in 0..self.rows.len() {
                if self.cell_diff(row_idx, col_idx, selected_targets).is_some() {
                    count += 1;
                }
            }
        }
        count
    }

    /// Live human-readable summary shown in the dialog header bar.
    pub fn selection_summary(&self, selected_targets: &BTreeSet<PeriodId>) -> String {
        let selected_count = self
            .periods
            .iter()
            .filter(|p| !p.is_source && selected_targets.contains(&p.period_id))
            .count();
        if selected_count == 0 {
            return String::from("Aucune période sélectionnée");
        }
        let period_part = if selected_count == 1 {
            String::from("1 période sélectionnée")
        } else {
            format!("{selected_count} périodes sélectionnées")
        };
        let mod_count = self.count_modifications(selected_targets);
        let mod_part = match mod_count {
            0 => String::from("aucune modification"),
            1 => String::from("1 modification"),
            n => format!("{n} modifications"),
        };
        format!("{period_part} · {mod_part}")
    }

    /// Tooltip text for a period column header.
    pub fn col_header_tooltip(
        &self,
        col_idx: usize,
        selected_targets: &BTreeSet<PeriodId>,
    ) -> Option<String> {
        let period = self.periods.get(col_idx)?;
        if period.is_source {
            Some(format!("{}\nPériode source", period.full_label))
        } else if selected_targets.contains(&period.period_id) {
            Some(format!(
                "{}\nCible sélectionnée\nCliquer pour désélectionner",
                period.full_label
            ))
        } else {
            Some(format!(
                "{}\nCliquer pour sélectionner comme cible",
                period.full_label
            ))
        }
    }

    /// Tooltip text for a body cell.
    pub fn cell_tooltip(
        &self,
        row_idx: usize,
        col_idx: usize,
        selected_targets: &BTreeSet<PeriodId>,
    ) -> Option<String> {
        let row = self.rows.get(row_idx)?;
        let period = self.periods.get(col_idx)?;
        let cell = row.cells.get(col_idx)?;
        let header = format!("{} · {}", row.row_title, period.short_title);
        let inactive_msg = self
            .inactive_tooltip
            .as_deref()
            .unwrap_or("Matière inactive sur cette période");

        if period.is_source {
            let state = match cell {
                DuplicateCell::Inactive => inactive_msg,
                DuplicateCell::Presence(true) => "Présent",
                DuplicateCell::Presence(false) => "Absent",
                DuplicateCell::Text { label, .. } => label.as_str(),
                DuplicateCell::Projected {
                    tooltip_current, ..
                } => tooltip_current.as_str(),
            };
            return Some(format!("{header}\nPériode source\n{state}"));
        }

        if selected_targets.contains(&period.period_id) {
            if let DuplicateCell::Projected {
                is_changed,
                tooltip_current,
                tooltip_diff,
                ..
            } = cell
            {
                return Some(if *is_changed {
                    format!("{header}\n{tooltip_diff}")
                } else {
                    format!("{header}\n{tooltip_current} (inchangé)")
                });
            }

            if let Some(diff) = self.cell_diff(row_idx, col_idx, selected_targets) {
                return Some(match diff {
                    CellDiff::Presence { before, after } => {
                        let b = if before { "Présent" } else { "Absent" };
                        let a = if after { "Présent" } else { "Absent" };
                        format!("{header}\nAvant : {b}\nAprès : {a}")
                    }
                    CellDiff::Text {
                        before_label,
                        after_label,
                        ..
                    }
                    | CellDiff::StackedText {
                        before_label,
                        after_label,
                        ..
                    } => format!("{header}\nAvant : {before_label}\nAprès : {after_label}"),
                });
            }

            if matches!(cell, DuplicateCell::Inactive) {
                return Some(match &self.inactive_tooltip {
                    Some(custom) => format!("{header}\n{custom} (inchangé)"),
                    None => format!("{header}\n{inactive_msg} : inchangée"),
                });
            }
            if self.is_source_inactive_for_active_target(row_idx, col_idx, selected_targets) {
                return Some(format!(
                    "{header}\nMatière inactive sur la période source : inchangée"
                ));
            }

            let state = match cell {
                DuplicateCell::Inactive | DuplicateCell::Projected { .. } => unreachable!(),
                DuplicateCell::Presence(true) => "Présent (inchangé)",
                DuplicateCell::Presence(false) => "Absent (inchangé)",
                DuplicateCell::Text { label, .. } => {
                    return Some(format!("{header}\n{label} (inchangé)"));
                }
            };
            return Some(format!("{header}\n{state}"));
        }

        let state = match cell {
            DuplicateCell::Inactive => inactive_msg,
            DuplicateCell::Presence(true) => "Présent",
            DuplicateCell::Presence(false) => "Absent",
            DuplicateCell::Text { label, .. } => label.as_str(),
            DuplicateCell::Projected {
                tooltip_current, ..
            } => tooltip_current.as_str(),
        };
        Some(format!("{header}\n{state}"))
    }
}

#[cfg(test)]
mod tests {
    use collomatique_state::Id;

    use super::*;

    fn pid(n: u64) -> PeriodId {
        unsafe { PeriodId::new(n) }
    }

    fn presence_sample() -> DuplicatePeriodDialogData {
        let p1 = pid(1);
        let p2 = pid(2);
        let p3 = pid(3);
        DuplicatePeriodDialogData {
            title: String::from("Dupliquer la période P1"),
            subtitle: String::from(
                "Cochez les périodes vers lesquelles copier les présences de P1.",
            ),
            source_period_id: p1,
            row_header_titles: vec![String::from("Nom"), String::from("Prénom")],
            periods: vec![
                DuplicatePeriodColumn {
                    period_id: p1,
                    short_title: String::from("P1"),
                    subtitle: String::from("Semaines 1 à 2"),
                    full_label: String::from("Période 1 (Semaines 1 à 2)"),
                    is_source: true,
                },
                DuplicatePeriodColumn {
                    period_id: p2,
                    short_title: String::from("P2"),
                    subtitle: String::from("Semaines 3 à 4"),
                    full_label: String::from("Période 2 (Semaines 3 à 4)"),
                    is_source: false,
                },
                DuplicatePeriodColumn {
                    period_id: p3,
                    short_title: String::from("P3"),
                    subtitle: String::from("Semaines 5 à 6"),
                    full_label: String::from("Période 3 (Semaines 5 à 6)"),
                    is_source: false,
                },
            ],
            rows: vec![
                // Alice: P1=present, P2=present (same), P3=absent (diff: false -> true)
                DuplicatePeriodRow {
                    labels: vec![String::from("Adam"), String::from("Alice")],
                    sublabel: None,
                    row_title: String::from("Alice Adam"),
                    row_bg: None,
                    is_relevant: true,
                    cells: vec![
                        DuplicateCell::Presence(true),
                        DuplicateCell::Presence(true),
                        DuplicateCell::Presence(false),
                    ],
                },
                // Bruno: P1=absent, P2=present (diff: true -> false), P3=absent (same)
                DuplicatePeriodRow {
                    labels: vec![String::from("Benoît"), String::from("Bruno")],
                    sublabel: None,
                    row_title: String::from("Bruno Benoît"),
                    row_bg: None,
                    is_relevant: true,
                    cells: vec![
                        DuplicateCell::Presence(false),
                        DuplicateCell::Presence(true),
                        DuplicateCell::Presence(false),
                    ],
                },
            ],
            inactive_tooltip: None,
            filter_relevant_label: None,
        }
    }

    fn associations_sample() -> DuplicatePeriodDialogData {
        let p1 = pid(1);
        let p2 = pid(2);
        let p3 = pid(3);
        let text = |k: Option<&str>, label: &str| DuplicateCell::Text {
            key: k.map(String::from),
            label: String::from(label),
            is_empty: k.is_none(),
        };
        DuplicatePeriodDialogData {
            title: String::from("Dupliquer la période P2"),
            subtitle: String::from(
                "Cochez les périodes vers lesquelles copier les associations de P2.",
            ),
            source_period_id: p2,
            row_header_titles: vec![String::from("Matière")],
            periods: vec![
                DuplicatePeriodColumn {
                    period_id: p1,
                    short_title: String::from("Période 1"),
                    subtitle: String::from("Semaines 1 à 2"),
                    full_label: String::from("Période 1 (Semaines 1 à 2)"),
                    is_source: false,
                },
                DuplicatePeriodColumn {
                    period_id: p2,
                    short_title: String::from("Période 2"),
                    subtitle: String::from("Semaines 3 à 4"),
                    full_label: String::from("Période 2 (Semaines 3 à 4)"),
                    is_source: true,
                },
                DuplicatePeriodColumn {
                    period_id: p3,
                    short_title: String::from("Période 3"),
                    subtitle: String::from("Semaines 5 à 6"),
                    full_label: String::from("Période 3 (Semaines 5 à 6)"),
                    is_source: false,
                },
            ],
            rows: vec![
                // Maths: P1=Aucune, P2(src)=Liste A, P3=Liste B -> P1 changes Aucune->Liste A, P3 changes Liste B->Liste A
                DuplicatePeriodRow {
                    labels: vec![String::from("Maths")],
                    sublabel: Some(String::from("3 élèves / groupe")),
                    row_title: String::from("Maths"),
                    row_bg: Some(Rgb::new(245, 245, 245)),
                    is_relevant: true,
                    cells: vec![
                        text(None, "Aucune"),
                        text(Some("gl1"), "Liste A"),
                        text(Some("gl2"), "Liste B"),
                    ],
                },
                // Physique: P1=Liste A, P2(src)=Inactive, P3=Liste B -> NEVER changes because source is Inactive
                DuplicatePeriodRow {
                    labels: vec![String::from("Physique")],
                    sublabel: Some(String::from("2 élèves / groupe")),
                    row_title: String::from("Physique"),
                    row_bg: Some(Rgb::new(255, 255, 255)),
                    is_relevant: true,
                    cells: vec![
                        text(Some("gl1"), "Liste A"),
                        DuplicateCell::Inactive,
                        text(Some("gl2"), "Liste B"),
                    ],
                },
                // Chimie: P1=Inactive, P2(src)=Liste A, P3=Liste A -> P1 inactive (unchanged), P3 same (unchanged)
                DuplicatePeriodRow {
                    labels: vec![String::from("Chimie")],
                    sublabel: Some(String::from("3 élèves / groupe")),
                    row_title: String::from("Chimie"),
                    row_bg: Some(Rgb::new(245, 245, 245)),
                    is_relevant: true,
                    cells: vec![
                        DuplicateCell::Inactive,
                        text(Some("gl1"), "Liste A"),
                        text(Some("gl1"), "Liste A"),
                    ],
                },
                // Anglais: P1=Liste A, P2(src)=Aucune, P3=Aucune -> P1 changes Liste A->Aucune, P3 unchanged
                DuplicatePeriodRow {
                    labels: vec![String::from("Anglais")],
                    sublabel: Some(String::from("3 élèves / groupe")),
                    row_title: String::from("Anglais"),
                    row_bg: Some(Rgb::new(255, 255, 255)),
                    is_relevant: true,
                    cells: vec![
                        text(Some("gl1"), "Liste A"),
                        text(None, "Aucune"),
                        text(None, "Aucune"),
                    ],
                },
            ],
            inactive_tooltip: None,
            filter_relevant_label: None,
        }
    }

    #[test]
    fn presence_diff_selection_and_tooltips() {
        let data = presence_sample();
        let p1 = pid(1);
        let p2 = pid(2);
        let p3 = pid(3);

        assert_eq!(data.source_col_idx(), Some(0));
        assert_eq!(data.target_count(), 2);
        assert_eq!(data.target_period_ids(), BTreeSet::from([p2, p3]));

        let mut selected = BTreeSet::new();
        assert_eq!(
            data.selection_summary(&selected),
            "Aucune période sélectionnée"
        );
        assert_eq!(data.count_modifications(&selected), 0);
        // Unselected columns have no diffs.
        assert_eq!(data.cell_diff(0, 2, &selected), None);
        assert_eq!(data.cell_diff(1, 1, &selected), None);

        // Toggling source is a no-op.
        assert!(!data.toggle_target(&mut selected, p1));
        assert!(selected.is_empty());

        // Toggle P2 on: Bruno changes true -> false (1 modification).
        assert!(data.toggle_target(&mut selected, p2));
        assert_eq!(selected, BTreeSet::from([p2]));
        assert_eq!(data.cell_diff(0, 1, &selected), None);
        assert_eq!(
            data.cell_diff(1, 1, &selected),
            Some(CellDiff::Presence {
                before: true,
                after: false
            })
        );
        assert_eq!(data.count_modifications(&selected), 1);
        assert_eq!(
            data.selection_summary(&selected),
            "1 période sélectionnée · 1 modification"
        );
        assert_eq!(
            data.cell_tooltip(1, 1, &selected).as_deref(),
            Some("Bruno Benoît · P2\nAvant : Présent\nAprès : Absent")
        );
        assert_eq!(
            data.cell_tooltip(0, 1, &selected).as_deref(),
            Some("Alice Adam · P2\nPrésent (inchangé)")
        );

        // Select all targets -> P2 + P3 (2 modifications total).
        assert!(!data.all_targets_selected(&selected));
        assert!(data.select_all_targets(&mut selected));
        assert!(data.all_targets_selected(&selected));
        assert!(!data.select_all_targets(&mut selected));
        assert_eq!(
            data.cell_diff(0, 2, &selected),
            Some(CellDiff::Presence {
                before: false,
                after: true
            })
        );
        assert_eq!(data.count_modifications(&selected), 2);
        assert_eq!(
            data.selection_summary(&selected),
            "2 périodes sélectionnées · 2 modifications"
        );
        assert_eq!(
            data.cell_tooltip(0, 2, &selected).as_deref(),
            Some("Alice Adam · P3\nAvant : Absent\nAprès : Présent")
        );

        // Deselect all.
        assert!(DuplicatePeriodDialogData::deselect_all_targets(
            &mut selected
        ));
        assert!(selected.is_empty());
        assert!(!DuplicatePeriodDialogData::deselect_all_targets(
            &mut selected
        ));
    }

    #[test]
    fn associations_diff_respects_inactive_on_source_and_target() {
        let data = associations_sample();
        let p1 = pid(1);
        let p3 = pid(3);

        let selected = BTreeSet::from([p1, p3]);

        // Maths: P1 Aucune -> Liste A, P3 Liste B -> Liste A
        assert_eq!(
            data.cell_diff(0, 0, &selected),
            Some(CellDiff::Text {
                before_label: "Aucune",
                before_empty: true,
                after_label: "Liste A",
                after_empty: false,
            })
        );
        assert_eq!(
            data.cell_diff(0, 2, &selected),
            Some(CellDiff::Text {
                before_label: "Liste B",
                before_empty: false,
                after_label: "Liste A",
                after_empty: false,
            })
        );

        // Physique: source P2 is Inactive -> neither P1 nor P3 changes!
        assert_eq!(data.cell_diff(1, 0, &selected), None);
        assert_eq!(data.cell_diff(1, 2, &selected), None);
        assert!(data.is_source_inactive_for_active_target(1, 0, &selected));
        assert_eq!(
            data.cell_tooltip(1, 0, &selected).as_deref(),
            Some("Physique · Période 1\nMatière inactive sur la période source : inchangée")
        );

        // Chimie: P1 is Inactive (unchanged), P3 equals source (unchanged).
        assert_eq!(data.cell_diff(2, 0, &selected), None);
        assert_eq!(data.cell_diff(2, 2, &selected), None);
        assert!(!data.is_source_inactive_for_active_target(2, 0, &selected));
        assert_eq!(
            data.cell_tooltip(2, 0, &selected).as_deref(),
            Some("Chimie · Période 1\nMatière inactive sur cette période : inchangée")
        );
        assert_eq!(
            data.cell_tooltip(2, 2, &selected).as_deref(),
            Some("Chimie · Période 3\nListe A (inchangé)")
        );

        // Anglais: P1 Liste A -> Aucune, P3 Aucune == Aucune (unchanged).
        assert_eq!(
            data.cell_diff(3, 0, &selected),
            Some(CellDiff::Text {
                before_label: "Liste A",
                before_empty: false,
                after_label: "Aucune",
                after_empty: true,
            })
        );
        assert_eq!(data.cell_diff(3, 2, &selected), None);

        // Total modifications across P1 + P3: Maths(P1), Maths(P3), Anglais(P1) = 3.
        assert_eq!(data.count_modifications(&selected), 3);
        assert_eq!(
            data.selection_summary(&selected),
            "2 périodes sélectionnées · 3 modifications"
        );

        // Column header tooltips.
        assert_eq!(
            data.col_header_tooltip(1, &selected).as_deref(),
            Some("Période 2 (Semaines 3 à 4)\nPériode source")
        );
        assert_eq!(
            data.col_header_tooltip(0, &selected).as_deref(),
            Some("Période 1 (Semaines 1 à 2)\nCible sélectionnée\nCliquer pour désélectionner")
        );
        let empty = BTreeSet::new();
        assert_eq!(
            data.col_header_tooltip(0, &empty).as_deref(),
            Some("Période 1 (Semaines 1 à 2)\nCliquer pour sélectionner comme cible")
        );
    }

    #[test]
    fn selection_summary_reports_zero_modifications_when_targets_match_source() {
        let p1 = pid(1);
        let p2 = pid(2);
        let data = DuplicatePeriodDialogData {
            title: String::from("Dupliquer la période P1"),
            subtitle: String::from("Test"),
            source_period_id: p1,
            row_header_titles: vec![String::from("Nom")],
            periods: vec![
                DuplicatePeriodColumn {
                    period_id: p1,
                    short_title: String::from("P1"),
                    subtitle: String::new(),
                    full_label: String::from("Période 1"),
                    is_source: true,
                },
                DuplicatePeriodColumn {
                    period_id: p2,
                    short_title: String::from("P2"),
                    subtitle: String::new(),
                    full_label: String::from("Période 2"),
                    is_source: false,
                },
            ],
            rows: vec![DuplicatePeriodRow {
                labels: vec![String::from("Adam")],
                sublabel: None,
                row_title: String::from("Adam"),
                row_bg: None,
                is_relevant: true,
                cells: vec![DuplicateCell::Presence(true), DuplicateCell::Presence(true)],
            }],
            inactive_tooltip: None,
            filter_relevant_label: None,
        };

        let selected = BTreeSet::from([p2]);
        assert_eq!(data.count_modifications(&selected), 0);
        assert_eq!(
            data.selection_summary(&selected),
            "1 période sélectionnée · aucune modification"
        );
    }

    fn projected_sample() -> DuplicatePeriodDialogData {
        let p1 = pid(1);
        let p2 = pid(2);
        let p3 = pid(3);
        let proj = |cur: &str,
                    cur_empty: bool,
                    after: &str,
                    after_empty: bool,
                    changed: bool,
                    tip_cur: &str,
                    tip_diff: &str| {
            DuplicateCell::Projected {
                current_label: String::from(cur),
                current_is_empty: cur_empty,
                after_label: String::from(after),
                after_is_empty: after_empty,
                is_changed: changed,
                tooltip_current: String::from(tip_cur),
                tooltip_diff: String::from(tip_diff),
            }
        };
        DuplicatePeriodDialogData {
            title: String::from("Dupliquer la période 1"),
            subtitle: String::from(
                "Cochez les périodes vers lesquelles copier les exceptions de la période 1.",
            ),
            source_period_id: p1,
            row_header_titles: vec![String::from("Nom"), String::from("Prénom")],
            periods: vec![
                DuplicatePeriodColumn {
                    period_id: p1,
                    short_title: String::from("Période 1"),
                    subtitle: String::from("Semaines 1 à 2"),
                    full_label: String::from("Période 1 (Semaines 1 à 2)"),
                    is_source: true,
                },
                DuplicatePeriodColumn {
                    period_id: p2,
                    short_title: String::from("Période 2"),
                    subtitle: String::from("Semaines 3 à 4"),
                    full_label: String::from("Période 2 (Semaines 3 à 4)"),
                    is_source: false,
                },
                DuplicatePeriodColumn {
                    period_id: p3,
                    short_title: String::from("Période 3"),
                    subtitle: String::from("Semaines 5 à 6"),
                    full_label: String::from("Période 3 (Semaines 5 à 6)"),
                    is_source: false,
                },
            ],
            rows: vec![
                // Alice (relevant): P1=1 exception, P2 changes Aucune->Lundi Midi : souple, P3 unchanged
                DuplicatePeriodRow {
                    labels: vec![String::from("Adam"), String::from("Alice")],
                    sublabel: None,
                    row_title: String::from("Alice Adam"),
                    row_bg: None,
                    is_relevant: true,
                    cells: vec![
                        proj(
                            "Lundi Midi : souple",
                            false,
                            "Lundi Midi : souple",
                            false,
                            false,
                            "Lundi Midi : souple",
                            "",
                        ),
                        proj(
                            "Aucune",
                            true,
                            "Lundi Midi : souple",
                            false,
                            true,
                            "Aucune exception",
                            "Avant : Aucune\nAprès : Lundi Midi : souple",
                        ),
                        proj(
                            "Lundi Midi : souple",
                            false,
                            "Lundi Midi : souple",
                            false,
                            false,
                            "Lundi Midi : souple",
                            "",
                        ),
                    ],
                },
                // Bruno (relevant): P1=Inactive (not enrolled), P2 has override cleared by copy, P3=Inactive
                DuplicatePeriodRow {
                    labels: vec![String::from("Benoît"), String::from("Bruno")],
                    sublabel: None,
                    row_title: String::from("Bruno Benoît"),
                    row_bg: None,
                    is_relevant: true,
                    cells: vec![
                        DuplicateCell::Inactive,
                        proj(
                            "2 exceptions",
                            false,
                            "Aucune",
                            true,
                            true,
                            "2 exceptions :\n- Lundi Midi : souple\n- Mardi Soir : ignorée",
                            "Avant : 2 exceptions\nAprès : Aucune",
                        ),
                        DuplicateCell::Inactive,
                    ],
                },
                // Claire (not relevant): Aucune everywhere
                DuplicatePeriodRow {
                    labels: vec![String::from("Caron"), String::from("Claire")],
                    sublabel: None,
                    row_title: String::from("Claire Caron"),
                    row_bg: None,
                    is_relevant: false,
                    cells: vec![
                        proj(
                            "Aucune",
                            true,
                            "Aucune",
                            true,
                            false,
                            "Aucune exception",
                            "",
                        ),
                        proj(
                            "Aucune",
                            true,
                            "Aucune",
                            true,
                            false,
                            "Aucune exception",
                            "",
                        ),
                        proj(
                            "Aucune",
                            true,
                            "Aucune",
                            true,
                            false,
                            "Aucune exception",
                            "",
                        ),
                    ],
                },
            ],
            inactive_tooltip: Some(String::from("Élève non concerné sur cette période")),
            filter_relevant_label: Some(String::from("Uniquement les élèves concernés")),
        }
    }

    #[test]
    fn projected_cells_diff_tooltips_and_relevance_filter() {
        let data = projected_sample();
        let p2 = pid(2);
        let p3 = pid(3);

        // Relevance helpers
        assert_eq!(data.relevant_row_count(), 2);
        assert_eq!(data.visible_row_indices(false), vec![0, 1, 2]);
        assert_eq!(data.visible_row_indices(true), vec![0, 1]);

        let empty = BTreeSet::new();
        // Unselected tooltips show tooltip_current / custom inactive_tooltip
        assert_eq!(
            data.cell_tooltip(0, 0, &empty).as_deref(),
            Some("Alice Adam · Période 1\nPériode source\nLundi Midi : souple")
        );
        assert_eq!(
            data.cell_tooltip(0, 1, &empty).as_deref(),
            Some("Alice Adam · Période 2\nAucune exception")
        );
        assert_eq!(
            data.cell_tooltip(1, 0, &empty).as_deref(),
            Some("Bruno Benoît · Période 1\nPériode source\nÉlève non concerné sur cette période")
        );
        assert_eq!(
            data.cell_tooltip(1, 2, &empty).as_deref(),
            Some("Bruno Benoît · Période 3\nÉlève non concerné sur cette période")
        );

        let selected = BTreeSet::from([p2, p3]);

        // Row 0 (Alice): P2 changes (StackedText), P3 unchanged
        assert_eq!(
            data.cell_diff(0, 1, &selected),
            Some(CellDiff::StackedText {
                before_label: "Aucune",
                before_empty: true,
                after_label: "Lundi Midi : souple",
                after_empty: false,
            })
        );
        assert_eq!(data.cell_diff(0, 2, &selected), None);
        assert_eq!(
            data.cell_tooltip(0, 1, &selected).as_deref(),
            Some("Alice Adam · Période 2\nAvant : Aucune\nAprès : Lundi Midi : souple")
        );
        assert_eq!(
            data.cell_tooltip(0, 2, &selected).as_deref(),
            Some("Alice Adam · Période 3\nLundi Midi : souple (inchangé)")
        );

        // Row 1 (Bruno): source is Inactive, yet P2 (Projected, is_changed=true) STILL produces a diff!
        assert!(!data.is_source_inactive_for_active_target(1, 1, &selected));
        assert_eq!(
            data.cell_diff(1, 1, &selected),
            Some(CellDiff::StackedText {
                before_label: "2 exceptions",
                before_empty: false,
                after_label: "Aucune",
                after_empty: true,
            })
        );
        assert_eq!(
            data.cell_tooltip(1, 1, &selected).as_deref(),
            Some("Bruno Benoît · Période 2\nAvant : 2 exceptions\nAprès : Aucune")
        );
        // Row 1 P3 is Inactive -> unchanged with custom inactive_tooltip
        assert_eq!(data.cell_diff(1, 2, &selected), None);
        assert_eq!(
            data.cell_tooltip(1, 2, &selected).as_deref(),
            Some("Bruno Benoît · Période 3\nÉlève non concerné sur cette période (inchangé)")
        );

        // Row 2 (Claire): unchanged everywhere
        assert_eq!(data.cell_diff(2, 1, &selected), None);
        assert_eq!(data.cell_diff(2, 2, &selected), None);

        // Total modifications: Alice P2 + Bruno P2 = 2
        assert_eq!(data.count_modifications(&selected), 2);
        assert_eq!(
            data.selection_summary(&selected),
            "2 périodes sélectionnées · 2 modifications"
        );
    }
}
