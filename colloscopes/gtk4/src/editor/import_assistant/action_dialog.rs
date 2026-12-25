//! Modal dialog to create or edit an [`ActionStep`].

use std::collections::BTreeMap;
use std::sync::Arc;

use collomatique_sheets::Sheet;
use gtk::pango;
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::prelude::{
    ComponentParts, ComponentSender, FactoryVecDeque, RelmWidgetExt, SimpleComponent,
};
use relm4::{adw, gtk};

use super::catalog;
use super::input_picker::{InputPickerData, InputPickerInput, InputPickerOutput, InputPickerRow};
use super::model::{
    ActionCall, ActionKind, ActionStep, EntityType, LiveColumn, PlanColId, Section, Step,
    ValueInput, ValueType, VarId, VarInfo,
};

/// The 6 Collomatique entity types that expose side-effect actions.
pub const ACTIONABLE_ENTITIES: [EntityType; 6] = [
    EntityType::Student,
    EntityType::Subject,
    EntityType::Teacher,
    EntityType::Slot,
    EntityType::Incompat,
    EntityType::GroupList,
];

pub struct ActionDialog {
    hidden: bool,
    move_front: bool,
    reset_scroll: bool,
    is_new: bool,

    section: Section,
    target_entity: EntityType,
    available_kinds: Vec<ActionKind>,
    kinds_model_dirty: bool,
    action: ActionCall,

    available_vars: Vec<VarInfo>,
    var_types: BTreeMap<VarId, ValueType>,
    sheet: Arc<Sheet>,
    columns: Arc<BTreeMap<PlanColId, LiveColumn>>,

    input_rows: FactoryVecDeque<InputPickerRow>,
}

#[derive(Debug)]
pub enum ActionDialogInput {
    Show {
        section: Section,
        step: ActionStep,
        is_new: bool,
        available_vars: Vec<VarInfo>,
        sheet: Arc<Sheet>,
        columns: Arc<BTreeMap<PlanColId, LiveColumn>>,
    },
    Cancel,
    Accept,

    EntitySelected(u32),
    ActionKindSelected(u32),
    InputChanged(usize, ValueInput),
    Ignore,
}

#[derive(Debug)]
pub enum ActionDialogOutput {
    Accepted(ActionStep),
    PresentParent,
}

impl ActionDialog {
    fn entities_model() -> gtk::StringList {
        let labels: Vec<&str> = ACTIONABLE_ENTITIES
            .iter()
            .map(|e| e.french_name())
            .collect();
        gtk::StringList::new(&labels)
    }

    fn selected_entity_index(&self) -> u32 {
        ACTIONABLE_ENTITIES
            .iter()
            .position(|e| *e == self.target_entity)
            .map(|i| i as u32)
            .unwrap_or(0)
    }

    fn kinds_model(&self) -> gtk::StringList {
        let labels: Vec<&str> = self
            .available_kinds
            .iter()
            .map(|k| catalog::action_meta(*k).label)
            .collect();
        gtk::StringList::new(&labels)
    }

    fn selected_kind_index(&self) -> u32 {
        let kind = self.action.kind();
        self.available_kinds
            .iter()
            .position(|k| *k == kind)
            .map(|i| i as u32)
            .unwrap_or(0)
    }

    fn window_title(&self) -> &'static str {
        if self.is_new {
            "Nouvelle action"
        } else {
            "Modifier l'action"
        }
    }

    fn description_text(&self) -> &'static str {
        catalog::action_meta(self.action.kind()).description
    }

    fn python_hint_text(&self) -> String {
        format!(
            "Python : {}",
            catalog::action_meta(self.action.kind()).python_hint
        )
    }

    fn iteration_caption(&self) -> Option<String> {
        let step = Step::Action(ActionStep {
            action: self.action.clone(),
        });
        let domain = step.list_domain(&self.var_types);
        if domain.is_empty() {
            return None;
        }
        let names: Vec<String> = domain
            .iter()
            .map(
                |id| match self.available_vars.iter().find(|v| v.id == *id) {
                    Some(v) if !v.name.trim().is_empty() => format!("« {} »", v.name.trim()),
                    _ => format!("var#{}", id.get()),
                },
            )
            .collect();
        if names.len() == 1 {
            Some(format!(
                "Itération automatique sur chaque élément de {}.",
                names[0]
            ))
        } else {
            Some(format!(
                "Itération automatique sur le produit cartésien de {}.",
                names.join(", ")
            ))
        }
    }

    fn sync_input_rows(&mut self) {
        let items: Vec<InputPickerData> = self
            .action
            .inputs()
            .into_iter()
            .map(|(val, expected)| InputPickerData {
                label: expected.field_label.to_owned(),
                base_type: expected.base_type,
                section: self.section,
                value: val.clone(),
                available_vars: self.available_vars.clone(),
                sheet: Arc::clone(&self.sheet),
                columns: Arc::clone(&self.columns),
                removable: false,
                can_remove: false,
                allow_list_vars: true,
            })
            .collect();

        crate::tools::factories::update_vec_deque(
            &mut self.input_rows,
            items.into_iter(),
            InputPickerInput::Update,
        );
    }
}

#[relm4::component(pub)]
impl SimpleComponent for ActionDialog {
    type Init = ();
    type Input = ActionDialogInput;
    type Output = ActionDialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            set_default_size: (660, 440),
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(model.window_title()),
            connect_close_request[sender] => move |_| {
                sender.input(ActionDialogInput::Cancel);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(ActionDialogInput::Cancel);
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                }
            },

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        #[watch]
                        set_title: model.window_title(),
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => ActionDialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        connect_clicked => ActionDialogInput::Accept,
                    },
                },

                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 12,
                    set_margin_all: 16,
                    set_hexpand: true,
                    set_vexpand: true,

                    // Linked 2-dropdown selector: Cible + Action
                    gtk::Box {
                        set_orientation: gtk::Orientation::Horizontal,
                        set_spacing: 10,
                        set_valign: gtk::Align::Center,

                        gtk::Label {
                            set_label: "Cible :",
                        },
                        #[name(entity_dropdown)]
                        gtk::DropDown {
                            set_model: Some(&Self::entities_model()),
                            #[track(model.selected_entity_index() != entity_dropdown.selected())]
                            #[block_signal(entity_changed)]
                            set_selected: model.selected_entity_index(),
                            connect_selected_notify[sender] => move |dd| {
                                let selected = dd.selected();
                                if selected != gtk::INVALID_LIST_POSITION {
                                    sender.input(ActionDialogInput::EntitySelected(selected));
                                }
                            } @entity_changed,
                        },

                        gtk::Label {
                            set_label: "Action :",
                        },
                        #[name(action_dropdown)]
                        gtk::DropDown {
                            set_hexpand: true,
                            #[track(model.kinds_model_dirty)]
                            #[block_signal(action_changed)]
                            set_model: Some(&model.kinds_model()),
                            #[track(model.selected_kind_index() != action_dropdown.selected() || model.kinds_model_dirty)]
                            #[block_signal(action_changed)]
                            set_selected: model.selected_kind_index(),
                            connect_selected_notify[sender] => move |dd| {
                                let selected = dd.selected();
                                if selected != gtk::INVALID_LIST_POSITION {
                                    sender.input(ActionDialogInput::ActionKindSelected(selected));
                                }
                            } @action_changed,
                        },
                    },

                    // Description + discrete Python hint
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,

                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            set_xalign: 0.0,
                            set_wrap: true,
                            #[watch]
                            set_label: model.description_text(),
                        },
                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            add_css_class: "monospace",
                            set_xalign: 0.0,
                            set_ellipsize: pango::EllipsizeMode::End,
                            #[watch]
                            set_label: &model.python_hint_text(),
                            #[watch]
                            set_tooltip_text: Some(&model.python_hint_text()),
                        },
                    },

                    // Dynamic InputPickerRows
                    #[name(scrolled_window)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 10,

                            #[local_ref]
                            inputs_box -> gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 8,
                            },

                            // Automatic Cartesian-iteration caption when list_domain is non-empty
                            gtk::Label {
                                add_css_class: "dimmed",
                                add_css_class: "caption",
                                set_xalign: 0.0,
                                set_wrap: true,
                                set_margin_top: 4,
                                #[watch]
                                set_visible: model.iteration_caption().is_some(),
                                #[watch]
                                set_label: &model.iteration_caption().unwrap_or_default(),
                            },
                        },
                    },
                },
            },
        }
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let input_rows = FactoryVecDeque::builder()
            .launch(gtk::Box::default())
            .forward(sender.input_sender(), |msg| match msg {
                InputPickerOutput::Changed(idx, val) => ActionDialogInput::InputChanged(idx, val),
                InputPickerOutput::Remove(_) => ActionDialogInput::Ignore,
            });

        let empty_sheet = Arc::new(Sheet::new(Vec::new(), Vec::new()).expect("empty sheet valid"));
        let empty_columns = Arc::new(BTreeMap::new());
        let target_entity = ACTIONABLE_ENTITIES[0];
        let available_kinds = ActionKind::for_entity(target_entity);
        let action = catalog::default_action_call(
            available_kinds[0],
            Section::PerRow,
            &[],
            &empty_sheet,
            &empty_columns,
        );

        let model = ActionDialog {
            hidden: true,
            move_front: false,
            reset_scroll: false,
            is_new: true,
            section: Section::PerRow,
            target_entity,
            available_kinds,
            kinds_model_dirty: true,
            action,
            available_vars: Vec::new(),
            var_types: BTreeMap::new(),
            sheet: empty_sheet,
            columns: empty_columns,
            input_rows,
        };

        let inputs_box = model.input_rows.widget();
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        self.reset_scroll = false;
        self.kinds_model_dirty = false;

        match msg {
            ActionDialogInput::Show {
                section,
                step,
                is_new,
                available_vars,
                sheet,
                columns,
            } => {
                self.hidden = false;
                self.move_front = true;
                self.reset_scroll = true;
                self.is_new = is_new;
                self.section = section;
                self.var_types = available_vars
                    .iter()
                    .map(|v| (v.id, v.value_type))
                    .collect();
                self.available_vars = available_vars;
                self.sheet = sheet;
                self.columns = columns;
                let new_entity = step.action.target_entity();
                if new_entity != self.target_entity {
                    self.target_entity = new_entity;
                    self.available_kinds = ActionKind::for_entity(new_entity);
                    self.kinds_model_dirty = true;
                }
                let mut action = step.action;
                catalog::resolve_unset_action_inputs(
                    &mut action,
                    self.section,
                    &self.available_vars,
                    &self.sheet,
                    &self.columns,
                );
                self.action = action;
                self.input_rows.guard().clear();
                self.sync_input_rows();
            }
            ActionDialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(ActionDialogOutput::PresentParent).unwrap();
                }
            }
            ActionDialogInput::Accept => {
                if !self.hidden {
                    let step = ActionStep {
                        action: self.action.clone(),
                    };
                    self.hidden = true;
                    sender.output(ActionDialogOutput::PresentParent).unwrap();
                    sender.output(ActionDialogOutput::Accepted(step)).unwrap();
                }
            }
            ActionDialogInput::EntitySelected(idx) => {
                let Some(&new_entity) = ACTIONABLE_ENTITIES.get(idx as usize) else {
                    return;
                };
                if new_entity == self.target_entity {
                    return;
                }
                self.target_entity = new_entity;
                self.available_kinds = ActionKind::for_entity(new_entity);
                self.kinds_model_dirty = true;
                self.action = catalog::default_action_call(
                    self.available_kinds[0],
                    self.section,
                    &self.available_vars,
                    &self.sheet,
                    &self.columns,
                );
                self.sync_input_rows();
            }
            ActionDialogInput::ActionKindSelected(idx) => {
                let Some(&new_kind) = self.available_kinds.get(idx as usize) else {
                    return;
                };
                if new_kind == self.action.kind() {
                    return;
                }
                self.action = catalog::default_action_call(
                    new_kind,
                    self.section,
                    &self.available_vars,
                    &self.sheet,
                    &self.columns,
                );
                self.sync_input_rows();
            }
            // Deliberately does NOT push `Update` back into `InputPickerRow` so
            // we avoid update bounce loops while keeping the iteration caption live.
            ActionDialogInput::InputChanged(idx, new_val) => {
                let mut slots = self.action.inputs_mut();
                if let Some(slot) = slots.get_mut(idx) {
                    **slot = new_val;
                }
            }
            ActionDialogInput::Ignore => {}
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.reset_scroll {
            widgets.scrolled_window.vadjustment().set_value(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn actionable_entities_cover_all_19_action_kinds() {
        let mut seen = HashSet::new();
        for entity in ACTIONABLE_ENTITIES {
            let kinds = ActionKind::for_entity(entity);
            assert!(
                !kinds.is_empty(),
                "Actionable entity {entity:?} should have at least one ActionKind"
            );
            for kind in kinds {
                assert!(
                    seen.insert(kind),
                    "Duplicate ActionKind {kind:?} across ACTIONABLE_ENTITIES"
                );
            }
        }

        assert_eq!(seen.len(), ActionKind::ALL.len());
        for kind in ActionKind::ALL {
            assert!(
                seen.contains(&kind),
                "ActionKind {kind:?} is missing from ACTIONABLE_ENTITIES"
            );
        }
    }
}
