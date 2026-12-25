//! Reusable step list widget (`Avant la boucle` / `Pour chaque ligne`) for Import Assistant v2.

use gtk::pango;
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryView;
use relm4::prelude::{
    Component, ComponentParts, ComponentSender, DynamicIndex, FactoryComponent, FactoryVecDeque,
};
use relm4::{FactorySender, adw, gtk};

use super::catalog;
use super::model::{DiagnosticSeverity, Section, ValueType};

// ============================================================================
// StepRow (FactoryComponent inside gtk::ListBox)
// ============================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepRowKind {
    Variable {
        name: Option<String>,
        value_type: ValueType,
    },
    Macro {
        name: String,
        value_type: ValueType,
    },
    Action,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StepRowData {
    pub kind: StepRowKind,
    pub summary: String,
    pub full_tooltip: String,
    pub diagnostic: Option<(DiagnosticSeverity, String)>,
    pub can_move_up: bool,
    pub can_move_down: bool,
}

#[derive(Debug)]
pub struct StepRow {
    index: DynamicIndex,
    data: StepRowData,
}

#[derive(Debug)]
pub enum StepRowInput {
    Update(StepRowData),
    MoveUp,
    MoveDown,
    Edit,
    Delete,
}

#[derive(Debug)]
pub enum StepRowOutput {
    MoveUp(usize),
    MoveDown(usize),
    Edit(usize),
    Delete(usize),
}

impl StepRow {
    fn badge_text(&self) -> String {
        match &self.data.kind {
            StepRowKind::Variable { name: None, .. } => String::from("Effet"),
            StepRowKind::Variable {
                name: Some(_),
                value_type,
            }
            | StepRowKind::Macro { value_type, .. } => catalog::format_type_badge(*value_type),
            StepRowKind::Action => String::from("Action"),
        }
    }

    fn badge_tooltip(&self) -> String {
        match &self.data.kind {
            StepRowKind::Variable { name: None, .. } => String::from(
                "Étape exécutée uniquement pour ses effets de bord (résultat non stocké dans une variable).",
            ),
            StepRowKind::Variable {
                name: Some(_),
                value_type,
            }
            | StepRowKind::Macro { value_type, .. } => catalog::type_badge_tooltip(*value_type),
            StepRowKind::Action => {
                String::from("Action effectuant une modification dans le document Collomatique.")
            }
        }
    }

    fn badge_css_classes(&self) -> [&'static str; 2] {
        match &self.data.kind {
            StepRowKind::Variable { name: None, .. } => ["caption", "dimmed"],
            StepRowKind::Variable {
                name: Some(_),
                value_type: ValueType::Option(_),
            }
            | StepRowKind::Macro {
                value_type: ValueType::Option(_),
                ..
            } => ["caption", "accent"],
            StepRowKind::Variable {
                name: Some(_),
                value_type: ValueType::List(_),
            }
            | StepRowKind::Macro {
                value_type: ValueType::List(_),
                ..
            } => ["caption", "warning"],
            StepRowKind::Action => ["caption", "dimmed"],
        }
    }

    fn is_macro(&self) -> bool {
        matches!(self.data.kind, StepRowKind::Macro { .. })
    }

    fn var_name_prefix(&self) -> String {
        match &self.data.kind {
            StepRowKind::Variable {
                name: Some(name), ..
            }
            | StepRowKind::Macro { name, .. } => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    String::from("(sans nom) =")
                } else {
                    format!("{trimmed} =")
                }
            }
            StepRowKind::Variable { name: None, .. } | StepRowKind::Action => String::new(),
        }
    }

    fn has_var_name(&self) -> bool {
        matches!(
            self.data.kind,
            StepRowKind::Variable { name: Some(_), .. } | StepRowKind::Macro { .. }
        )
    }

    fn diagnostic_icon(&self) -> &'static str {
        match self.data.diagnostic {
            Some((DiagnosticSeverity::Error, _)) => "dialog-error-symbolic",
            Some((DiagnosticSeverity::Warning, _)) => "dialog-warning-symbolic",
            None => "dialog-information-symbolic",
        }
    }

    fn diagnostic_css_classes(&self) -> [&'static str; 1] {
        match self.data.diagnostic {
            Some((DiagnosticSeverity::Error, _)) => ["error"],
            Some((DiagnosticSeverity::Warning, _)) => ["warning"],
            None => ["dimmed"],
        }
    }

    fn diagnostic_tooltip(&self) -> Option<&str> {
        self.data.diagnostic.as_ref().map(|(_, msg)| msg.as_str())
    }
}

#[relm4::factory(pub)]
impl FactoryComponent for StepRow {
    type Init = StepRowData;
    type Input = StepRowInput;
    type Output = StepRowOutput;
    type CommandOutput = ();
    type ParentWidget = gtk::ListBox;

    view! {
        #[root]
        gtk::ListBoxRow {
            set_activatable: false,
            set_selectable: false,

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 8,
                set_margin_top: 6,
                set_margin_bottom: 6,
                set_margin_start: 10,
                set_margin_end: 6,
                set_valign: gtk::Align::Center,

                // Compact theme-aware pill badge
                gtk::Box {
                    add_css_class: "card",
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_tooltip_text: Some(&self.badge_tooltip()),

                    gtk::Label {
                        set_use_markup: false,
                        set_margin_start: 6,
                        set_margin_end: 6,
                        set_margin_top: 2,
                        set_margin_bottom: 2,
                        #[watch]
                        set_label: &self.badge_text(),
                        #[watch]
                        set_css_classes: &self.badge_css_classes(),
                    },
                },

                // Subtle secondary "Macro" pill badge
                gtk::Box {
                    add_css_class: "card",
                    set_valign: gtk::Align::Center,
                    set_tooltip_text: Some(
                        "Macro : étape raccourcie qui se développe en étapes élémentaires lors de la génération.",
                    ),
                    #[watch]
                    set_visible: self.is_macro(),

                    gtk::Label {
                        set_margin_start: 6,
                        set_margin_end: 6,
                        set_margin_top: 2,
                        set_margin_bottom: 2,
                        set_label: "Macro",
                        add_css_class: "caption",
                        add_css_class: "dimmed",
                    },
                },

                // Bold variable name + "="
                gtk::Label {
                    add_css_class: "heading",
                    set_use_markup: false,
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: self.has_var_name(),
                    #[watch]
                    set_label: &self.var_name_prefix(),
                },

                // Ellipsized French summary with full tooltip
                gtk::Label {
                    set_use_markup: false,
                    set_hexpand: true,
                    set_halign: gtk::Align::Start,
                    set_valign: gtk::Align::Center,
                    set_ellipsize: pango::EllipsizeMode::End,
                    #[watch]
                    set_label: &self.data.summary,
                    #[watch]
                    set_tooltip_text: Some(&self.data.full_tooltip),
                },

                // Inline Error/Warning icon with diagnostic tooltip
                gtk::Image {
                    set_valign: gtk::Align::Center,
                    #[watch]
                    set_visible: self.data.diagnostic.is_some(),
                    #[watch]
                    set_icon_name: Some(self.diagnostic_icon()),
                    #[watch]
                    set_css_classes: &self.diagnostic_css_classes(),
                    #[watch]
                    set_tooltip_text: self.diagnostic_tooltip(),
                },

                // Reorder / Edit / Delete buttons
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 2,
                    set_valign: gtk::Align::Center,

                    gtk::Button {
                        add_css_class: "flat",
                        set_icon_name: "go-up-symbolic",
                        set_tooltip_text: Some("Monter"),
                        #[watch]
                        set_sensitive: self.data.can_move_up,
                        connect_clicked[sender] => move |_| {
                            sender.input(StepRowInput::MoveUp);
                        },
                    },
                    gtk::Button {
                        add_css_class: "flat",
                        set_icon_name: "go-down-symbolic",
                        set_tooltip_text: Some("Descendre"),
                        #[watch]
                        set_sensitive: self.data.can_move_down,
                        connect_clicked[sender] => move |_| {
                            sender.input(StepRowInput::MoveDown);
                        },
                    },
                    gtk::Button {
                        add_css_class: "flat",
                        set_icon_name: "document-edit-symbolic",
                        set_tooltip_text: Some("Modifier"),
                        connect_clicked[sender] => move |_| {
                            sender.input(StepRowInput::Edit);
                        },
                    },
                    gtk::Button {
                        add_css_class: "flat",
                        set_icon_name: "edit-delete-symbolic",
                        set_tooltip_text: Some("Supprimer"),
                        connect_clicked[sender] => move |_| {
                            sender.input(StepRowInput::Delete);
                        },
                    },
                },
            },
        }
    }

    fn init_model(data: Self::Init, index: &DynamicIndex, _sender: FactorySender<Self>) -> Self {
        Self {
            index: index.clone(),
            data,
        }
    }

    fn init_widgets(
        &mut self,
        _index: &DynamicIndex,
        root: Self::Root,
        _returned_widget: &<Self::ParentWidget as FactoryView>::ReturnedWidget,
        sender: FactorySender<Self>,
    ) -> Self::Widgets {
        let widgets = view_output!();
        widgets
    }

    fn update(&mut self, msg: Self::Input, sender: FactorySender<Self>) {
        match msg {
            StepRowInput::Update(data) => {
                self.data = data;
            }
            StepRowInput::MoveUp => {
                sender
                    .output_sender()
                    .send(StepRowOutput::MoveUp(self.index.current_index()))
                    .unwrap();
            }
            StepRowInput::MoveDown => {
                sender
                    .output_sender()
                    .send(StepRowOutput::MoveDown(self.index.current_index()))
                    .unwrap();
            }
            StepRowInput::Edit => {
                sender
                    .output_sender()
                    .send(StepRowOutput::Edit(self.index.current_index()))
                    .unwrap();
            }
            StepRowInput::Delete => {
                sender
                    .output_sender()
                    .send(StepRowOutput::Delete(self.index.current_index()))
                    .unwrap();
            }
        }
    }
}

// ============================================================================
// StepList (Component, Init = StepListInit)
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepListInit {
    pub section: Section,
    pub show_title: bool,
}

pub struct StepList {
    section: Section,
    show_title: bool,
    is_empty: bool,
    rows: FactoryVecDeque<StepRow>,
}

#[derive(Debug)]
pub enum StepListInput {
    Update(Vec<StepRowData>),
    RowMoveUp(usize),
    RowMoveDown(usize),
    RowEdit(usize),
    RowDelete(usize),
    AddMacroLookupOrCreate,
    AddMacroEnsurePeriods,
    AddVariable,
    AddAction,
}

#[derive(Debug)]
pub enum StepListOutput {
    AddMacroLookupOrCreate(Section),
    AddMacroEnsurePeriods(Section),
    AddVariable(Section),
    AddAction(Section),
    Edit(Section, usize),
    Delete(Section, usize),
    MoveUp(Section, usize),
    MoveDown(Section, usize),
}

impl StepList {
    fn section_subtitle(&self) -> &'static str {
        match self.section {
            Section::BeforeLoop => {
                "Exécuté une seule fois avant le parcours du tableau (sans accès aux colonnes)."
            }
            Section::PerRow => "Exécuté une fois pour chaque ligne importée du tableau.",
        }
    }

    fn empty_state_hint(&self) -> &'static str {
        match self.section {
            Section::BeforeLoop => {
                "Utilisez les boutons ci-dessous pour ajouter une étape préalable (par exemple, s'assurer qu'il existe des périodes)."
            }
            Section::PerRow => {
                "Utilisez les boutons ci-dessous pour rechercher ou créer des entités, extraire des valeurs ou ajouter des actions."
            }
        }
    }
}

#[relm4::component(pub)]
impl Component for StepList {
    type Init = StepListInit;
    type Input = StepListInput;
    type Output = StepListOutput;
    type CommandOutput = ();

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 6,
            set_hexpand: true,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 2,

                gtk::Label {
                    add_css_class: "heading",
                    set_halign: gtk::Align::Start,
                    set_visible: model.show_title,
                    set_label: catalog::section_label(model.section),
                },
                gtk::Label {
                    add_css_class: "dimmed",
                    add_css_class: "caption",
                    set_halign: gtk::Align::Start,
                    set_wrap: true,
                    set_label: model.section_subtitle(),
                },
            },

            // Empty state card
            gtk::Box {
                add_css_class: "card",
                set_orientation: gtk::Orientation::Vertical,
                set_halign: gtk::Align::Fill,
                #[watch]
                set_visible: model.is_empty,

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 4,
                    set_margin_top: 18,
                    set_margin_bottom: 18,
                    set_margin_start: 16,
                    set_margin_end: 16,

                    gtk::Label {
                        add_css_class: "heading",
                        set_halign: gtk::Align::Center,
                        set_justify: gtk::Justification::Center,
                        set_wrap: true,
                        set_label: "Aucune étape dans cette section",
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_halign: gtk::Align::Center,
                        set_justify: gtk::Justification::Center,
                        set_wrap: true,
                        set_label: model.empty_state_hint(),
                    },
                },
            },

            #[local_ref]
            rows_box -> gtk::ListBox {
                add_css_class: "boxed-list",
                set_selection_mode: gtk::SelectionMode::None,
                #[watch]
                set_visible: !model.is_empty,
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 8,
                set_margin_top: 2,

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 8,

                    gtk::Button {
                        set_tooltip_text: Some(
                            "Ajouter une macro « Chercher ou créer une entité »",
                        ),
                        #[wrap(Some)]
                        set_child = &adw::ButtonContent {
                            set_icon_name: "list-add-symbolic",
                            set_label: "Chercher ou créer",
                        },
                        connect_clicked => StepListInput::AddMacroLookupOrCreate,
                    },
                    gtk::Button {
                        set_tooltip_text: Some(
                            "Ajouter une macro « S'assurer qu'il existe des périodes »",
                        ),
                        #[wrap(Some)]
                        set_child = &adw::ButtonContent {
                            set_icon_name: "list-add-symbolic",
                            set_label: "Périodes",
                        },
                        connect_clicked => StepListInput::AddMacroEnsurePeriods,
                    },
                    gtk::Button {
                        set_icon_name: "list-add-symbolic",
                        set_tooltip_text: Some("Ajouter une autre variable"),
                        connect_clicked => StepListInput::AddVariable,
                    },
                },

                gtk::Box {
                    set_hexpand: true,
                },

                gtk::Button {
                    set_tooltip_text: Some("Ajouter une action modifiant le document"),
                    #[wrap(Some)]
                    set_child = &adw::ButtonContent {
                        set_icon_name: "list-add-symbolic",
                        set_label: "Action",
                    },
                    connect_clicked => StepListInput::AddAction,
                },
            },
        }
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let rows = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .forward(sender.input_sender(), |msg| match msg {
                StepRowOutput::MoveUp(idx) => StepListInput::RowMoveUp(idx),
                StepRowOutput::MoveDown(idx) => StepListInput::RowMoveDown(idx),
                StepRowOutput::Edit(idx) => StepListInput::RowEdit(idx),
                StepRowOutput::Delete(idx) => StepListInput::RowDelete(idx),
            });

        let model = StepList {
            section: init.section,
            show_title: init.show_title,
            is_empty: true,
            rows,
        };

        let rows_box = model.rows.widget();
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match msg {
            StepListInput::Update(items) => {
                self.is_empty = items.is_empty();
                crate::tools::factories::update_vec_deque(
                    &mut self.rows,
                    items.into_iter(),
                    StepRowInput::Update,
                );
            }
            StepListInput::RowMoveUp(idx) => {
                sender
                    .output(StepListOutput::MoveUp(self.section, idx))
                    .unwrap();
            }
            StepListInput::RowMoveDown(idx) => {
                sender
                    .output(StepListOutput::MoveDown(self.section, idx))
                    .unwrap();
            }
            StepListInput::RowEdit(idx) => {
                sender
                    .output(StepListOutput::Edit(self.section, idx))
                    .unwrap();
            }
            StepListInput::RowDelete(idx) => {
                sender
                    .output(StepListOutput::Delete(self.section, idx))
                    .unwrap();
            }
            StepListInput::AddMacroLookupOrCreate => {
                sender
                    .output(StepListOutput::AddMacroLookupOrCreate(self.section))
                    .unwrap();
            }
            StepListInput::AddMacroEnsurePeriods => {
                sender
                    .output(StepListOutput::AddMacroEnsurePeriods(self.section))
                    .unwrap();
            }
            StepListInput::AddVariable => {
                sender
                    .output(StepListOutput::AddVariable(self.section))
                    .unwrap();
            }
            StepListInput::AddAction => {
                sender
                    .output(StepListOutput::AddAction(self.section))
                    .unwrap();
            }
        }
    }
}
