//! Import Assistant v2 — Panel 2: read-only sheet preview + declarative plan editor.

use std::sync::Arc;

use collomatique_sheets::{Cell, RowId, Sheet};
use gtk::pango;
use gtk::prelude::{
    AdjustmentExt, BoxExt, EditableExt, EntryExt, OrientableExt, ScrollableExt, WidgetExt,
};
use relm4::prelude::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use crate::tools::dynamic_column_view::{DynamicColumnView, LabelColumn};

use super::action_dialog::{ActionDialog, ActionDialogInput, ActionDialogOutput};
use super::catalog;
use super::macro_dialog::{MacroDialog, MacroDialogInput, MacroDialogOutput, deduplicate_var_name};
use super::model::{
    ActionKind, ActionStep, BaseType, ColumnRefMode, DiagnosticLocation, DiagnosticSeverity,
    EntityType, FunctionKind, ImportPlan, LookupOrCreateEntity, MacroStep, PlanDiagnostic,
    ScalarType, Section, Step, ValueType, VarId, VarInfo, VariableStep,
};
use super::step_list::{
    StepList, StepListInit, StepListInput, StepListOutput, StepRowData, StepRowKind,
};
use super::variable_dialog::{VariableDialog, VariableDialogInput, VariableDialogOutput};

// ============================================================================
// Pure helpers
// ============================================================================

const COLUMN_REF_MODES: [ColumnRefMode; 2] = [ColumnRefMode::ByHeader, ColumnRefMode::ByIndex];

fn default_column_ref_mode(sheet: &Sheet) -> ColumnRefMode {
    if sheet.headers().any(|h| h.is_some()) {
        ColumnRefMode::ByHeader
    } else {
        ColumnRefMode::ByIndex
    }
}

/// Picks a sensible default [`ActionKind`] for a newly added action step based
/// on the most recently defined actionable entity variables currently in scope.
fn default_action_kind_for(available_vars: &[VarInfo]) -> ActionKind {
    let has_entity = |entity: EntityType| {
        available_vars
            .iter()
            .any(|v| v.value_type.base_type() == BaseType::Entity(entity))
    };

    for var in available_vars.iter().rev() {
        let Some(entity) = var.value_type.base_type().as_entity() else {
            continue;
        };
        match entity {
            EntityType::Student => {
                if has_entity(EntityType::Subject) {
                    return ActionKind::AssignStudentToSubject;
                }
                return ActionKind::SetStudentEmail;
            }
            EntityType::Subject => {
                if has_entity(EntityType::Student) {
                    return ActionKind::AssignStudentToSubject;
                }
                if has_entity(EntityType::GroupList) {
                    return ActionKind::AssociateSubjectGroupList;
                }
                return ActionKind::SetSubjectDuration;
            }
            EntityType::Teacher => {
                if has_entity(EntityType::Subject) {
                    return ActionKind::AttachTeacherToSubject;
                }
                return ActionKind::SetTeacherEmail;
            }
            EntityType::Slot => return ActionKind::SetSlotExtraInfo,
            EntityType::Incompat => return ActionKind::AddIncompatTimeSlot,
            EntityType::GroupList => return ActionKind::AddStudentToGroup,
            EntityType::WeekPattern | EntityType::Period => {}
        }
    }

    ActionKind::AssignStudentToSubject
}

/// Display state for the collapsible "Avant la boucle" `gtk::Expander` header.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BeforeLoopExpanderState {
    label: String,
    css_class: &'static str,
    collapsed_diagnostic: Option<(DiagnosticSeverity, String)>,
}

fn before_loop_expander_state(
    step_count: usize,
    expanded: bool,
    diagnostics: &[PlanDiagnostic],
) -> BeforeLoopExpanderState {
    let (label, css_class) = match step_count {
        0 => (String::from("Avant la boucle (aucune étape)"), "dimmed"),
        1 => (String::from("Avant la boucle (1 étape)"), "heading"),
        n => (format!("Avant la boucle ({n} étapes)"), "heading"),
    };

    let collapsed_diagnostic = if expanded {
        None
    } else {
        let section_diags: Vec<&PlanDiagnostic> = diagnostics
            .iter()
            .filter(|d| {
                matches!(
                    d.location,
                    DiagnosticLocation::Step {
                        section: Section::BeforeLoop,
                        ..
                    }
                )
            })
            .collect();
        if section_diags.is_empty() {
            None
        } else {
            let severity = if section_diags
                .iter()
                .any(|d| d.severity == DiagnosticSeverity::Error)
            {
                DiagnosticSeverity::Error
            } else {
                DiagnosticSeverity::Warning
            };
            let tooltip = section_diags
                .iter()
                .map(|d| {
                    let sev = match d.severity {
                        DiagnosticSeverity::Error => "Erreur",
                        DiagnosticSeverity::Warning => "Avertissement",
                    };
                    let step_num = match d.location {
                        DiagnosticLocation::Step { index, .. } => index + 1,
                        DiagnosticLocation::Plan => 0,
                    };
                    format!("[{sev} — étape #{step_num}] {}", d.message)
                })
                .collect::<Vec<_>>()
                .join("\n");
            Some((severity, tooltip))
        }
    };

    BeforeLoopExpanderState {
        label,
        css_class,
        collapsed_diagnostic,
    }
}

/// Summarizes plan validation diagnostics for the Panel 2 banner.
struct ValidationBanner {
    severity: DiagnosticSeverity,
    summary: String,
    tooltip: String,
}

fn summarize_diagnostics(diagnostics: &[PlanDiagnostic]) -> Option<ValidationBanner> {
    if diagnostics.is_empty() {
        return None;
    }

    let errors: Vec<&PlanDiagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Error)
        .collect();
    let warnings: Vec<&PlanDiagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == DiagnosticSeverity::Warning)
        .collect();

    let (severity, summary) = if !errors.is_empty() {
        let first = &errors[0].message;
        let text = if errors.len() == 1 {
            format!("1 erreur : {first}")
        } else {
            format!("{} erreurs — {first}", errors.len())
        };
        (DiagnosticSeverity::Error, text)
    } else {
        let first = &warnings[0].message;
        let text = if warnings.len() == 1 {
            format!("1 avertissement : {first}")
        } else {
            format!("{} avertissements — {first}", warnings.len())
        };
        (DiagnosticSeverity::Warning, text)
    };

    let tooltip = diagnostics
        .iter()
        .map(|d| {
            let sev = match d.severity {
                DiagnosticSeverity::Error => "Erreur",
                DiagnosticSeverity::Warning => "Avertissement",
            };
            let loc = match d.location {
                DiagnosticLocation::Plan => String::from("Plan"),
                DiagnosticLocation::Step { section, index } => {
                    format!("{} #{}", catalog::section_label(section), index + 1)
                }
            };
            format!("[{sev} — {loc}] {}", d.message)
        })
        .collect::<Vec<_>>()
        .join("\n");

    Some(ValidationBanner {
        severity,
        summary,
        tooltip,
    })
}

// ============================================================================
// Read-only preview column view
// ============================================================================

struct PreviewRow {
    row: RowId,
    cells: Vec<String>,
}

#[derive(Clone)]
struct PreviewColumn {
    title: String,
    cell: Option<usize>,
}

impl LabelColumn for PreviewColumn {
    type Item = PreviewRow;
    type Value = String;

    fn column_name(&self) -> String {
        self.title.clone()
    }

    fn resize_enabled(&self) -> bool {
        true
    }

    fn get_cell_value(&self, item: &Self::Item) -> Self::Value {
        match self.cell {
            None => (item.row.get() + 1).to_string(),
            Some(pos) => item.cells.get(pos).cloned().unwrap_or_default(),
        }
    }
}

// ============================================================================
// ConfigPanel (Component, Init = adw::Window)
// ============================================================================

#[derive(Clone, Copy, Debug)]
enum PendingEdit {
    NewVariable(Section),
    EditVariable(Section, usize),
    NewAction(Section),
    EditAction(Section, usize),
}

pub struct ConfigPanel {
    sheet: Arc<Sheet>,
    plan: ImportPlan,
    user_chose_column_ref_mode: bool,
    diagnostics: Vec<PlanDiagnostic>,
    banner: Option<ValidationBanner>,
    before_loop_expanded: bool,
    prev_before_loop_empty: bool,
    before_loop_expander: BeforeLoopExpanderState,
    pending_edit: Option<PendingEdit>,

    column_view: DynamicColumnView<PreviewRow, gtk::NoSelection>,
    before_loop_list: Controller<StepList>,
    per_row_list: Controller<StepList>,
    variable_dialog: Controller<VariableDialog>,
    action_dialog: Controller<ActionDialog>,
    macro_dialog: Controller<MacroDialog>,
}

#[derive(Debug)]
pub enum ConfigPanelInput {
    /// Clears the current plan when a fresh file is opened in the assistant.
    Reset,
    /// Loads the sheet produced by Panel 1 while preserving any existing plan
    /// configured during the same assistant session.
    SetSheet(Sheet),
    /// Loads a pre-populated plan (e.g. reopened from an existing script)
    /// together with the active sheet produced by Panel 1.
    LoadPlan {
        sheet: Sheet,
        plan: ImportPlan,
    },
    /// Emits [`ConfigPanelOutput::PlanReady`] if the plan has no errors.
    Finish,

    ColumnRefModeSelected(u32),
    TransactionLabelChanged(String),
    BeforeLoopExpandedChanged(bool),

    AddMacroLookupOrCreate(Section),
    AddMacroEnsurePeriods(Section),
    AddVariable(Section),
    AddAction(Section),
    EditStep(Section, usize),
    DeleteStep(Section, usize),
    MoveStepUp(Section, usize),
    MoveStepDown(Section, usize),

    VariableAccepted(VariableStep),
    ActionAccepted(ActionStep),
    MacroSaved {
        section: Section,
        edit_index: Option<usize>,
        step: MacroStep,
    },
    MacroUnfold {
        section: Section,
        index: usize,
        step: MacroStep,
    },
    DialogPresentParent,
}

#[derive(Debug)]
pub enum ConfigPanelOutput {
    ValidityChanged { can_continue: bool, has_steps: bool },
    PlanReady(ImportPlan),
    PresentParent,
}

impl ConfigPanel {
    fn column_ref_mode_model() -> gtk::StringList {
        let labels: Vec<&str> = COLUMN_REF_MODES
            .iter()
            .map(|m| catalog::column_ref_mode_label(*m))
            .collect();
        gtk::StringList::new(&labels)
    }

    fn selected_column_ref_mode_index(&self) -> u32 {
        COLUMN_REF_MODES
            .iter()
            .position(|m| *m == self.plan.column_ref_mode)
            .map(|i| i as u32)
            .unwrap_or(0)
    }

    fn banner_css_classes(&self) -> [&'static str; 2] {
        match self.banner.as_ref().map(|b| b.severity) {
            Some(DiagnosticSeverity::Error) => ["frame", "error"],
            _ => ["frame", "warning"],
        }
    }

    fn banner_icon_name(&self) -> &'static str {
        match self.banner.as_ref().map(|b| b.severity) {
            Some(DiagnosticSeverity::Error) => "dialog-error-symbolic",
            _ => "dialog-warning-symbolic",
        }
    }

    fn banner_summary(&self) -> &str {
        self.banner.as_ref().map_or("", |b| b.summary.as_str())
    }

    fn banner_tooltip(&self) -> Option<&str> {
        self.banner.as_ref().map(|b| b.tooltip.as_str())
    }

    fn refresh_before_loop_expander(&mut self) {
        self.before_loop_expander = before_loop_expander_state(
            self.plan.before_loop.len(),
            self.before_loop_expanded,
            &self.diagnostics,
        );
    }

    fn before_loop_diag_icon(&self) -> &'static str {
        match self.before_loop_expander.collapsed_diagnostic {
            Some((DiagnosticSeverity::Error, _)) => "dialog-error-symbolic",
            Some((DiagnosticSeverity::Warning, _)) => "dialog-warning-symbolic",
            None => "dialog-information-symbolic",
        }
    }

    fn before_loop_diag_css_classes(&self) -> [&'static str; 1] {
        match self.before_loop_expander.collapsed_diagnostic {
            Some((DiagnosticSeverity::Error, _)) => ["error"],
            Some((DiagnosticSeverity::Warning, _)) => ["warning"],
            None => ["dimmed"],
        }
    }

    fn before_loop_diag_tooltip(&self) -> Option<&str> {
        self.before_loop_expander
            .collapsed_diagnostic
            .as_ref()
            .map(|(_, msg)| msg.as_str())
    }

    fn existing_var_names(&self, exclude: Option<(Section, usize)>) -> Vec<String> {
        let mut names = Vec::new();
        for section in [Section::BeforeLoop, Section::PerRow] {
            for (index, step) in self.plan.section(section).iter().enumerate() {
                if exclude == Some((section, index)) {
                    continue;
                }
                if let Some(raw) = step.var_name() {
                    let trimmed = raw.trim();
                    if !trimmed.is_empty() {
                        names.push(trimmed.to_owned());
                    }
                }
            }
        }
        names
    }

    fn rebuild_preview(&mut self) {
        // Reset scroll before rebuilding columns so GTK4's ColumnView never
        // leaves cells clipped at a stale scroll offset.
        if let Some(hadj) = self.column_view.view.hadjustment() {
            hadj.set_value(0.0);
        }
        if let Some(vadj) = self.column_view.view.vadjustment() {
            vadj.set_value(0.0);
        }

        let rows: Vec<PreviewRow> = self
            .sheet
            .rows()
            .map(|(row, cells)| PreviewRow {
                row,
                cells: cells.iter().map(Cell::to_string).collect(),
            })
            .collect();

        let titles: Vec<String> = self
            .sheet
            .headers()
            .enumerate()
            .map(|(pos, header)| match header {
                Some(header) => format!("{} — {header}", pos + 1),
                None => format!("Colonne {}", pos + 1),
            })
            .collect();

        self.column_view.clear_columns();
        self.column_view.clear();
        self.column_view.extend_from_iter(rows);

        self.column_view.append_column(PreviewColumn {
            title: String::from("Ligne"),
            cell: None,
        });
        for (pos, title) in titles.into_iter().enumerate() {
            self.column_view.append_column(PreviewColumn {
                title,
                cell: Some(pos),
            });
        }
    }

    fn build_step_rows(&self, section: Section) -> Vec<StepRowData> {
        let var_types = self.plan.infer_var_types();
        let steps = self.plan.section(section);
        let len = steps.len();

        steps
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let loc = DiagnosticLocation::Step { section, index };
                let step_diags: Vec<&PlanDiagnostic> = self
                    .diagnostics
                    .iter()
                    .filter(|d| d.location == loc)
                    .collect();

                let diagnostic = if step_diags.is_empty() {
                    None
                } else {
                    let severity = if step_diags
                        .iter()
                        .any(|d| d.severity == DiagnosticSeverity::Error)
                    {
                        DiagnosticSeverity::Error
                    } else {
                        DiagnosticSeverity::Warning
                    };
                    let tooltip = step_diags
                        .iter()
                        .map(|d| d.message.as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    Some((severity, tooltip))
                };

                let (kind, summary, full_tooltip) = match step {
                    Step::Variable(var) => {
                        let value_type = var_types
                            .get(&var.id)
                            .copied()
                            .unwrap_or(ValueType::Option(var.base_type));
                        let summary =
                            catalog::summarize_variable_step(var, &self.plan, &self.sheet);
                        let full = catalog::summarize_step(step, &self.plan, &self.sheet);
                        (
                            StepRowKind::Variable {
                                name: var.name.clone(),
                                value_type,
                            },
                            summary,
                            full,
                        )
                    }
                    Step::Action(act) => {
                        let summary = catalog::summarize_action_step(act, &self.plan, &self.sheet);
                        (StepRowKind::Action, summary.clone(), summary)
                    }
                    Step::Macro(m) => {
                        let value_type = var_types
                            .get(&m.id)
                            .copied()
                            .unwrap_or_else(|| m.infer_value_type(&var_types));
                        let summary = catalog::summarize_macro_step(m, &self.plan, &self.sheet);
                        let full = catalog::summarize_step(step, &self.plan, &self.sheet);
                        (
                            StepRowKind::Macro {
                                name: m.name.clone(),
                                value_type,
                            },
                            summary,
                            full,
                        )
                    }
                };

                StepRowData {
                    kind,
                    summary,
                    full_tooltip,
                    diagnostic,
                    can_move_up: index > 0,
                    can_move_down: index + 1 < len,
                }
            })
            .collect()
    }

    fn sync_plan_state(&mut self, sender: &ComponentSender<Self>) {
        self.diagnostics = self.plan.validate(&self.sheet);
        self.banner = summarize_diagnostics(&self.diagnostics);

        let now_empty = self.plan.before_loop.is_empty();
        if self.prev_before_loop_empty && !now_empty {
            self.before_loop_expanded = true;
        }
        self.prev_before_loop_empty = now_empty;
        self.refresh_before_loop_expander();

        let before_rows = self.build_step_rows(Section::BeforeLoop);
        let per_row_rows = self.build_step_rows(Section::PerRow);
        self.before_loop_list
            .emit(StepListInput::Update(before_rows));
        self.per_row_list.emit(StepListInput::Update(per_row_rows));

        let has_errors = self
            .diagnostics
            .iter()
            .any(|d| d.severity == DiagnosticSeverity::Error);
        sender
            .output(ConfigPanelOutput::ValidityChanged {
                can_continue: !has_errors,
                has_steps: self.plan.has_steps(),
            })
            .unwrap();
    }
}

#[relm4::component(pub)]
impl Component for ConfigPanel {
    type Init = adw::Window;
    type Input = ConfigPanelInput;
    type Output = ConfigPanelOutput;
    type CommandOutput = ();

    view! {
        #[root]
        gtk::Paned {
            set_orientation: gtk::Orientation::Vertical,
            set_hexpand: true,
            set_vexpand: true,
            set_position: 210,
            set_resize_start_child: true,
            set_resize_end_child: true,
            set_shrink_start_child: false,
            set_shrink_end_child: false,

            #[wrap(Some)]
            set_start_child = &gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_margin_top: 10,
                set_margin_bottom: 6,
                set_margin_start: 15,
                set_margin_end: 15,
                set_height_request: 120,

                gtk::Frame {
                    set_hexpand: true,
                    set_vexpand: true,

                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),

                        #[local_ref]
                        column_view_widget -> gtk::ColumnView {
                            set_reorderable: false,
                            set_show_row_separators: true,
                            set_show_column_separators: true,
                        },
                    },
                },
            },

            #[wrap(Some)]
            set_end_child = &gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 10,
                set_margin_top: 8,
                set_margin_bottom: 12,
                set_margin_start: 15,
                set_margin_end: 15,
                set_hexpand: true,
                set_vexpand: true,

                // Options bar
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 12,
                    set_valign: gtk::Align::Center,

                    gtk::Label {
                        set_label: "Référencer les colonnes :",
                    },
                    #[name(col_ref_dropdown)]
                    gtk::DropDown {
                        set_model: Some(&Self::column_ref_mode_model()),
                        #[track(model.selected_column_ref_mode_index() != col_ref_dropdown.selected())]
                        #[block_signal(col_ref_mode_changed)]
                        set_selected: model.selected_column_ref_mode_index(),
                        connect_selected_notify[sender] => move |dd| {
                            let selected = dd.selected();
                            if selected != gtk::INVALID_LIST_POSITION {
                                sender.input(ConfigPanelInput::ColumnRefModeSelected(selected));
                            }
                        } @col_ref_mode_changed,
                    },

                    gtk::Label {
                        set_margin_start: 8,
                        set_label: "Libellé de l'opération :",
                    },
                    #[name(tx_label_entry)]
                    gtk::Entry {
                        set_hexpand: true,
                        set_placeholder_text: Some("Importation"),
                        #[track(model.plan.transaction_label.as_str() != tx_label_entry.text().as_str())]
                        #[block_signal(tx_label_changed)]
                        set_text: &model.plan.transaction_label,
                        connect_changed[sender] => move |entry| {
                            sender.input(ConfigPanelInput::TransactionLabelChanged(
                                entry.text().into(),
                            ));
                        } @tx_label_changed,
                    },
                },

                // Validation banner
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: model.banner.is_some(),
                    #[watch]
                    set_css_classes: &model.banner_css_classes(),
                    #[watch]
                    set_tooltip_text: model.banner_tooltip(),

                    gtk::Image {
                        set_margin_start: 8,
                        set_margin_top: 6,
                        set_margin_bottom: 6,
                        #[watch]
                        set_icon_name: Some(model.banner_icon_name()),
                    },
                    gtk::Label {
                        set_use_markup: false,
                        set_hexpand: true,
                        set_halign: gtk::Align::Start,
                        set_margin_end: 8,
                        set_margin_top: 6,
                        set_margin_bottom: 6,
                        set_ellipsize: pango::EllipsizeMode::End,
                        #[watch]
                        set_label: model.banner_summary(),
                    },
                },

                // Scrollable step lists
                gtk::ScrolledWindow {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 14,
                        set_margin_top: 4,
                        set_margin_bottom: 4,

                        #[name(before_loop_expander)]
                        gtk::Expander {
                            #[track(model.before_loop_expanded != before_loop_expander.is_expanded())]
                            #[block_signal(before_loop_expanded_changed)]
                            set_expanded: model.before_loop_expanded,
                            connect_expanded_notify[sender] => move |exp| {
                                sender.input(ConfigPanelInput::BeforeLoopExpandedChanged(
                                    exp.is_expanded(),
                                ));
                            } @before_loop_expanded_changed,

                            #[wrap(Some)]
                            set_label_widget = &gtk::Box {
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 6,
                                set_valign: gtk::Align::Center,

                                gtk::Label {
                                    #[watch]
                                    set_label: &model.before_loop_expander.label,
                                    #[watch]
                                    set_css_classes: &[model.before_loop_expander.css_class],
                                },

                                gtk::Image {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_visible: model.before_loop_expander.collapsed_diagnostic.is_some(),
                                    #[watch]
                                    set_icon_name: Some(model.before_loop_diag_icon()),
                                    #[watch]
                                    set_css_classes: &model.before_loop_diag_css_classes(),
                                    #[watch]
                                    set_tooltip_text: model.before_loop_diag_tooltip(),
                                },
                            },

                            #[wrap(Some)]
                            set_child = &gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_margin_top: 6,

                                append: model.before_loop_list.widget(),
                            },
                        },

                        append: model.per_row_list.widget(),
                    },
                },
            },
        }
    }

    fn init(
        parent_window: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let column_view: DynamicColumnView<PreviewRow, gtk::NoSelection> = DynamicColumnView::new();

        let forward_step_list = |msg| match msg {
            StepListOutput::AddMacroLookupOrCreate(s) => {
                ConfigPanelInput::AddMacroLookupOrCreate(s)
            }
            StepListOutput::AddMacroEnsurePeriods(s) => ConfigPanelInput::AddMacroEnsurePeriods(s),
            StepListOutput::AddVariable(s) => ConfigPanelInput::AddVariable(s),
            StepListOutput::AddAction(s) => ConfigPanelInput::AddAction(s),
            StepListOutput::Edit(s, i) => ConfigPanelInput::EditStep(s, i),
            StepListOutput::Delete(s, i) => ConfigPanelInput::DeleteStep(s, i),
            StepListOutput::MoveUp(s, i) => ConfigPanelInput::MoveStepUp(s, i),
            StepListOutput::MoveDown(s, i) => ConfigPanelInput::MoveStepDown(s, i),
        };

        let before_loop_list = StepList::builder()
            .launch(StepListInit {
                section: Section::BeforeLoop,
                show_title: false,
            })
            .forward(sender.input_sender(), forward_step_list);
        let per_row_list = StepList::builder()
            .launch(StepListInit {
                section: Section::PerRow,
                show_title: true,
            })
            .forward(sender.input_sender(), forward_step_list);

        let variable_dialog = VariableDialog::builder()
            .transient_for(&parent_window)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                VariableDialogOutput::Accepted(step) => ConfigPanelInput::VariableAccepted(step),
                VariableDialogOutput::PresentParent => ConfigPanelInput::DialogPresentParent,
            });

        let action_dialog = ActionDialog::builder()
            .transient_for(&parent_window)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                ActionDialogOutput::Accepted(step) => ConfigPanelInput::ActionAccepted(step),
                ActionDialogOutput::PresentParent => ConfigPanelInput::DialogPresentParent,
            });

        let macro_dialog = MacroDialog::builder()
            .transient_for(&parent_window)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                MacroDialogOutput::Saved {
                    section,
                    edit_index,
                    step,
                } => ConfigPanelInput::MacroSaved {
                    section,
                    edit_index,
                    step,
                },
                MacroDialogOutput::Unfold {
                    section,
                    index,
                    step,
                } => ConfigPanelInput::MacroUnfold {
                    section,
                    index,
                    step,
                },
                MacroDialogOutput::PresentParent => ConfigPanelInput::DialogPresentParent,
            });

        let empty_sheet = Arc::new(Sheet::new(Vec::new(), Vec::new()).expect("empty sheet valid"));

        let model = ConfigPanel {
            sheet: empty_sheet,
            plan: ImportPlan::new(),
            user_chose_column_ref_mode: false,
            diagnostics: Vec::new(),
            banner: None,
            before_loop_expanded: false,
            prev_before_loop_empty: true,
            before_loop_expander: before_loop_expander_state(0, false, &[]),
            pending_edit: None,
            column_view,
            before_loop_list,
            per_row_list,
            variable_dialog,
            action_dialog,
            macro_dialog,
        };

        let column_view_widget = &model.column_view.view;
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match msg {
            ConfigPanelInput::Reset => {
                self.sheet =
                    Arc::new(Sheet::new(Vec::new(), Vec::new()).expect("empty sheet valid"));
                self.plan = ImportPlan::new();
                self.user_chose_column_ref_mode = false;
                self.before_loop_expanded = false;
                self.prev_before_loop_empty = true;
                self.pending_edit = None;
                if let Some(hadj) = self.column_view.view.hadjustment() {
                    hadj.set_value(0.0);
                }
                if let Some(vadj) = self.column_view.view.vadjustment() {
                    vadj.set_value(0.0);
                }
                self.column_view.clear_columns();
                self.column_view.clear();
                self.sync_plan_state(&sender);
            }
            ConfigPanelInput::SetSheet(sheet) => {
                self.sheet = Arc::new(sheet);
                self.plan.sync_columns(&self.sheet);
                if !self.user_chose_column_ref_mode {
                    self.plan.column_ref_mode = default_column_ref_mode(&self.sheet);
                }
                self.rebuild_preview();
                self.sync_plan_state(&sender);
            }
            ConfigPanelInput::LoadPlan { sheet, plan } => {
                self.sheet = Arc::new(sheet);
                self.plan = plan;
                self.plan.sync_columns(&self.sheet);
                self.user_chose_column_ref_mode = true;
                self.before_loop_expanded = !self.plan.before_loop.is_empty();
                self.prev_before_loop_empty = self.plan.before_loop.is_empty();
                self.pending_edit = None;
                self.rebuild_preview();
                self.sync_plan_state(&sender);
            }
            ConfigPanelInput::Finish => {
                if !self.plan.has_errors(&self.sheet) {
                    sender
                        .output(ConfigPanelOutput::PlanReady(self.plan.clone()))
                        .unwrap();
                }
            }
            ConfigPanelInput::ColumnRefModeSelected(idx) => {
                let Some(&mode) = COLUMN_REF_MODES.get(idx as usize) else {
                    return;
                };
                if self.plan.column_ref_mode != mode {
                    self.plan.column_ref_mode = mode;
                    self.user_chose_column_ref_mode = true;
                    self.sync_plan_state(&sender);
                }
            }
            ConfigPanelInput::TransactionLabelChanged(label) => {
                if self.plan.transaction_label != label {
                    self.plan.transaction_label = label;
                    self.sync_plan_state(&sender);
                }
            }
            ConfigPanelInput::BeforeLoopExpandedChanged(expanded) => {
                if self.before_loop_expanded != expanded {
                    self.before_loop_expanded = expanded;
                    self.refresh_before_loop_expander();
                }
            }
            ConfigPanelInput::AddMacroLookupOrCreate(section) => {
                let idx = self.plan.section(section).len();
                let available_vars = self.plan.available_vars_before(section, idx);
                let existing_var_names = self.existing_var_names(None);
                let mut kind = catalog::default_lookup_or_create(
                    LookupOrCreateEntity::Student,
                    section,
                    &available_vars,
                    &self.sheet,
                    self.plan.columns(),
                );
                catalog::resolve_unset_macro_inputs(
                    &mut kind,
                    section,
                    &available_vars,
                    &self.sheet,
                    self.plan.columns(),
                );
                let name = deduplicate_var_name(
                    catalog::macro_default_var_name(&kind),
                    &existing_var_names,
                );
                let step = MacroStep {
                    // Actual VarId is allocated via `plan.alloc_var_id()` only on save.
                    id: VarId::new(0),
                    name,
                    kind,
                };
                self.macro_dialog.emit(MacroDialogInput::Show {
                    section,
                    edit_index: None,
                    step,
                    available_vars,
                    existing_var_names,
                    sheet: Arc::clone(&self.sheet),
                    columns: Arc::new(self.plan.columns().clone()),
                });
            }
            ConfigPanelInput::AddMacroEnsurePeriods(section) => {
                let idx = self.plan.section(section).len();
                let available_vars = self.plan.available_vars_before(section, idx);
                let existing_var_names = self.existing_var_names(None);
                let mut kind = catalog::default_ensure_periods();
                catalog::resolve_unset_macro_inputs(
                    &mut kind,
                    section,
                    &available_vars,
                    &self.sheet,
                    self.plan.columns(),
                );
                let name = deduplicate_var_name(
                    catalog::macro_default_var_name(&kind),
                    &existing_var_names,
                );
                let step = MacroStep {
                    // Actual VarId is allocated via `plan.alloc_var_id()` only on save.
                    id: VarId::new(0),
                    name,
                    kind,
                };
                self.macro_dialog.emit(MacroDialogInput::Show {
                    section,
                    edit_index: None,
                    step,
                    available_vars,
                    existing_var_names,
                    sheet: Arc::clone(&self.sheet),
                    columns: Arc::new(self.plan.columns().clone()),
                });
            }
            ConfigPanelInput::AddVariable(section) => {
                let idx = self.plan.section(section).len();
                let available_vars = self.plan.available_vars_before(section, idx);
                let (base_type, default_kind) = match section {
                    Section::BeforeLoop => (
                        BaseType::Entity(EntityType::Period),
                        FunctionKind::LookupPeriod,
                    ),
                    Section::PerRow => (BaseType::Scalar(ScalarType::Text), FunctionKind::Value),
                };
                let step = VariableStep {
                    // Actual VarId is allocated via `plan.alloc_var_id()` only on save.
                    id: VarId::new(0),
                    name: Some(String::new()),
                    base_type,
                    fallbacks: vec![catalog::default_function_call(
                        default_kind,
                        base_type,
                        section,
                        &available_vars,
                        &self.sheet,
                        self.plan.columns(),
                    )],
                };
                let existing_var_names = self.existing_var_names(None);
                self.pending_edit = Some(PendingEdit::NewVariable(section));
                self.variable_dialog.emit(VariableDialogInput::Show {
                    section,
                    step,
                    is_new: true,
                    available_vars,
                    existing_var_names,
                    sheet: Arc::clone(&self.sheet),
                    columns: Arc::new(self.plan.columns().clone()),
                });
            }
            ConfigPanelInput::AddAction(section) => {
                let idx = self.plan.section(section).len();
                let available_vars = self.plan.available_vars_before(section, idx);
                let kind = default_action_kind_for(&available_vars);
                let step = ActionStep {
                    action: catalog::default_action_call(
                        kind,
                        section,
                        &available_vars,
                        &self.sheet,
                        self.plan.columns(),
                    ),
                };
                self.pending_edit = Some(PendingEdit::NewAction(section));
                self.action_dialog.emit(ActionDialogInput::Show {
                    section,
                    step,
                    is_new: true,
                    available_vars,
                    sheet: Arc::clone(&self.sheet),
                    columns: Arc::new(self.plan.columns().clone()),
                });
            }
            ConfigPanelInput::EditStep(section, index) => {
                let Some(step) = self.plan.section(section).get(index).cloned() else {
                    return;
                };
                let available_vars = self.plan.available_vars_before(section, index);
                match step {
                    Step::Variable(var) => {
                        let existing_var_names = self.existing_var_names(Some((section, index)));
                        self.pending_edit = Some(PendingEdit::EditVariable(section, index));
                        self.variable_dialog.emit(VariableDialogInput::Show {
                            section,
                            step: var,
                            is_new: false,
                            available_vars,
                            existing_var_names,
                            sheet: Arc::clone(&self.sheet),
                            columns: Arc::new(self.plan.columns().clone()),
                        });
                    }
                    Step::Action(act) => {
                        self.pending_edit = Some(PendingEdit::EditAction(section, index));
                        self.action_dialog.emit(ActionDialogInput::Show {
                            section,
                            step: act,
                            is_new: false,
                            available_vars,
                            sheet: Arc::clone(&self.sheet),
                            columns: Arc::new(self.plan.columns().clone()),
                        });
                    }
                    Step::Macro(m) => {
                        let existing_var_names = self.existing_var_names(Some((section, index)));
                        self.macro_dialog.emit(MacroDialogInput::Show {
                            section,
                            edit_index: Some(index),
                            step: m,
                            available_vars,
                            existing_var_names,
                            sheet: Arc::clone(&self.sheet),
                            columns: Arc::new(self.plan.columns().clone()),
                        });
                    }
                }
            }
            ConfigPanelInput::DeleteStep(section, index) => {
                if self.plan.remove_step(section, index).is_some() {
                    self.sync_plan_state(&sender);
                }
            }
            ConfigPanelInput::MoveStepUp(section, index) => {
                if self.plan.move_step_up(section, index) {
                    self.sync_plan_state(&sender);
                }
            }
            ConfigPanelInput::MoveStepDown(section, index) => {
                if self.plan.move_step_down(section, index) {
                    self.sync_plan_state(&sender);
                }
            }
            ConfigPanelInput::VariableAccepted(mut step) => {
                let Some(edit) = self.pending_edit.take() else {
                    return;
                };
                match edit {
                    PendingEdit::NewVariable(section) => {
                        step.id = self.plan.alloc_var_id();
                        self.plan.push_step(section, Step::Variable(step));
                    }
                    PendingEdit::EditVariable(section, index) => {
                        self.plan.update_step(section, index, Step::Variable(step));
                    }
                    PendingEdit::NewAction(_) | PendingEdit::EditAction(_, _) => return,
                }
                self.sync_plan_state(&sender);
            }
            ConfigPanelInput::ActionAccepted(step) => {
                let Some(edit) = self.pending_edit.take() else {
                    return;
                };
                match edit {
                    PendingEdit::NewAction(section) => {
                        self.plan.push_step(section, Step::Action(step));
                    }
                    PendingEdit::EditAction(section, index) => {
                        self.plan.update_step(section, index, Step::Action(step));
                    }
                    PendingEdit::NewVariable(_) | PendingEdit::EditVariable(_, _) => return,
                }
                self.sync_plan_state(&sender);
            }
            ConfigPanelInput::MacroSaved {
                section,
                edit_index,
                mut step,
            } => {
                match edit_index {
                    None => {
                        step.id = self.plan.alloc_var_id();
                        self.plan.push_step(section, Step::Macro(step));
                    }
                    Some(index) => {
                        self.plan.update_step(section, index, Step::Macro(step));
                    }
                }
                self.sync_plan_state(&sender);
            }
            ConfigPanelInput::MacroUnfold {
                section,
                index,
                step,
            } => {
                if self.plan.update_step(section, index, Step::Macro(step))
                    && self.plan.unfold_macro(section, index)
                {
                    self.sync_plan_state(&sender);
                }
            }
            ConfigPanelInput::DialogPresentParent => {
                sender.output(ConfigPanelOutput::PresentParent).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collomatique_sheets::ColId;

    #[test]
    fn default_column_ref_mode_matches_sheet_headers() {
        let with_headers = Sheet::new(
            vec![
                (ColId::new(0), Some("Nom".into())),
                (ColId::new(1), Some("Prénom".into())),
            ],
            Vec::new(),
        )
        .unwrap();
        assert_eq!(
            default_column_ref_mode(&with_headers),
            ColumnRefMode::ByHeader
        );

        let without_headers = Sheet::new(
            vec![(ColId::new(0), None), (ColId::new(1), None)],
            Vec::new(),
        )
        .unwrap();
        assert_eq!(
            default_column_ref_mode(&without_headers),
            ColumnRefMode::ByIndex
        );
    }

    #[test]
    fn default_action_kind_tracks_recent_entities_in_scope() {
        assert_eq!(
            default_action_kind_for(&[]),
            ActionKind::AssignStudentToSubject
        );

        let student_only = vec![VarInfo {
            id: VarId::new(1),
            name: String::from("eleve"),
            value_type: ValueType::Option(BaseType::Entity(EntityType::Student)),
            section: Section::PerRow,
            step_index: 0,
        }];
        assert_eq!(
            default_action_kind_for(&student_only),
            ActionKind::SetStudentEmail
        );

        let student_and_subject = vec![
            student_only[0].clone(),
            VarInfo {
                id: VarId::new(2),
                name: String::from("matieres"),
                value_type: ValueType::List(BaseType::Entity(EntityType::Subject)),
                section: Section::PerRow,
                step_index: 1,
            },
        ];
        assert_eq!(
            default_action_kind_for(&student_and_subject),
            ActionKind::AssignStudentToSubject
        );

        let teacher_only = vec![VarInfo {
            id: VarId::new(3),
            name: String::from("colleur"),
            value_type: ValueType::Option(BaseType::Entity(EntityType::Teacher)),
            section: Section::PerRow,
            step_index: 0,
        }];
        assert_eq!(
            default_action_kind_for(&teacher_only),
            ActionKind::SetTeacherEmail
        );
    }

    #[test]
    fn before_loop_expander_label_and_css_reflect_step_count() {
        let empty = before_loop_expander_state(0, false, &[]);
        assert_eq!(empty.label, "Avant la boucle (aucune étape)");
        assert_eq!(empty.css_class, "dimmed");
        assert!(empty.collapsed_diagnostic.is_none());

        let one = before_loop_expander_state(1, true, &[]);
        assert_eq!(one.label, "Avant la boucle (1 étape)");
        assert_eq!(one.css_class, "heading");
        assert!(one.collapsed_diagnostic.is_none());

        let many = before_loop_expander_state(3, false, &[]);
        assert_eq!(many.label, "Avant la boucle (3 étapes)");
        assert_eq!(many.css_class, "heading");
        assert!(many.collapsed_diagnostic.is_none());
    }

    #[test]
    fn before_loop_expander_collapsed_diagnostics_filter_and_prioritize_errors() {
        let diags = vec![
            PlanDiagnostic {
                location: DiagnosticLocation::Plan,
                severity: DiagnosticSeverity::Warning,
                message: String::from("Plan warning"),
            },
            PlanDiagnostic {
                location: DiagnosticLocation::Step {
                    section: Section::PerRow,
                    index: 0,
                },
                severity: DiagnosticSeverity::Error,
                message: String::from("Per-row error"),
            },
            PlanDiagnostic {
                location: DiagnosticLocation::Step {
                    section: Section::BeforeLoop,
                    index: 0,
                },
                severity: DiagnosticSeverity::Warning,
                message: String::from("Avertissement avant boucle"),
            },
        ];

        // Hidden when expanded
        let expanded = before_loop_expander_state(1, true, &diags);
        assert!(expanded.collapsed_diagnostic.is_none());

        // Warning when collapsed with only BeforeLoop warning (ignores PerRow error)
        let collapsed_warn = before_loop_expander_state(1, false, &diags);
        let (sev, tip) = collapsed_warn.collapsed_diagnostic.unwrap();
        assert_eq!(sev, DiagnosticSeverity::Warning);
        assert!(tip.contains("Avertissement avant boucle"));
        assert!(!tip.contains("Per-row error"));
        assert!(!tip.contains("Plan warning"));

        // Error takes precedence when a BeforeLoop error is also present
        let mut with_error = diags;
        with_error.push(PlanDiagnostic {
            location: DiagnosticLocation::Step {
                section: Section::BeforeLoop,
                index: 1,
            },
            severity: DiagnosticSeverity::Error,
            message: String::from("Erreur avant boucle"),
        });
        let collapsed_err = before_loop_expander_state(2, false, &with_error);
        let (sev, tip) = collapsed_err.collapsed_diagnostic.unwrap();
        assert_eq!(sev, DiagnosticSeverity::Error);
        assert!(tip.contains("Avertissement avant boucle"));
        assert!(tip.contains("Erreur avant boucle"));
    }
}
