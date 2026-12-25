use std::collections::BTreeSet;

use adw::prelude::{ActionRowExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, ListBoxRowExt, OrientableExt, WidgetExt};
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};
use relm4::{adw, gtk};

use collomatique_ops::WeekPatternsUpdateOp;

use super::{WeekPatternContext, WeekPatternOwner, dialog};

pub struct PickerInit {
    pub group_title: &'static str,
    pub group_description: Option<&'static str>,
    pub parent_window: adw::Window,
}

#[derive(Debug)]
enum DialogReason {
    New,
    Edit(collomatique_state_colloscopes::WeekPatternId),
}

pub struct Picker {
    ctx: WeekPatternContext,
    owner: Option<WeekPatternOwner>,
    ordered_week_patterns: Vec<(collomatique_state_colloscopes::WeekPatternId, String)>,
    selected_id: Option<collomatique_state_colloscopes::WeekPatternId>,
    selected_index: u32,
    should_redraw: bool,
    pending_new_from_ids: Option<BTreeSet<collomatique_state_colloscopes::WeekPatternId>>,
    dialog_reason: DialogReason,
    dialog: Controller<dialog::Dialog>,
}

#[derive(Debug)]
pub enum PickerInput {
    /// Reset state when the enclosing entity dialog opens.
    Reset {
        ctx: WeekPatternContext,
        selected: Option<collomatique_state_colloscopes::WeekPatternId>,
        owner: Option<WeekPatternOwner>,
    },
    /// Refresh available week patterns while the enclosing dialog may be open
    /// (e.g. after creating or editing a pattern inline).
    RefreshContext(WeekPatternContext),
    DropdownChanged(u32),
    NewClicked,
    EditClicked,
    DialogAccepted(collomatique_state_colloscopes::week_patterns::WeekPattern),
    DialogPresentParent,
}

#[derive(Debug)]
pub enum PickerOutput {
    SelectionChanged(Option<collomatique_state_colloscopes::WeekPatternId>),
    WeekPatternOp(WeekPatternsUpdateOp),
    /// The nested week-pattern dialog closed: bring the enclosing params dialog
    /// back to the front.
    PresentParent,
}

impl Picker {
    fn build_ordered_week_patterns(&mut self) {
        let mut patterns: Vec<_> = self
            .ctx
            .week_patterns
            .week_pattern_map
            .iter()
            .map(|(id, wp)| (id, wp.name.clone()))
            .collect();
        patterns.sort_by_key(|(id, name)| (name.clone(), *id));
        self.ordered_week_patterns = patterns;
    }

    fn generate_model(&self) -> gtk::StringList {
        let names: Vec<_> = ["Aucun"]
            .into_iter()
            .chain(
                self.ordered_week_patterns
                    .iter()
                    .map(|(_id, name)| name.as_str()),
            )
            .collect();
        gtk::StringList::new(&names[..])
    }

    fn id_to_index(&self, id_opt: Option<collomatique_state_colloscopes::WeekPatternId>) -> u32 {
        let Some(target) = id_opt else {
            return 0;
        };
        for (i, (id, _)) in self.ordered_week_patterns.iter().enumerate() {
            if *id == target {
                return (i as u32) + 1;
            }
        }
        0
    }

    fn index_to_id(&self, selected: u32) -> Option<collomatique_state_colloscopes::WeekPatternId> {
        if selected == 0 || selected == gtk::INVALID_LIST_POSITION {
            return None;
        }
        self.ordered_week_patterns
            .get((selected - 1) as usize)
            .map(|(id, _)| *id)
    }

    fn selected_subtitle(&self) -> String {
        match self.selected_id {
            None => String::from("Toutes les semaines de colles"),
            Some(id) => match self.ctx.week_patterns.week_pattern_map.get(&id) {
                Some(wp) => self.ctx.format_pattern_subtitle(wp),
                None => String::from("Toutes les semaines de colles"),
            },
        }
    }

    fn edit_tooltip(&self) -> &'static str {
        if self.selected_id.is_some() {
            "Modifier le modèle sélectionné"
        } else {
            "Sélectionnez un modèle pour le modifier"
        }
    }
}

#[relm4::component(pub)]
impl Component for Picker {
    type Init = PickerInit;
    type Input = PickerInput;
    type Output = PickerOutput;
    type CommandOutput = ();

    view! {
        #[root]
        adw::PreferencesGroup {
            set_title: params.group_title,
            set_description: params.group_description,
            set_hexpand: true,
            #[wrap(Some)]
            set_header_suffix = &gtk::Button {
                add_css_class: "flat",
                set_valign: gtk::Align::Center,
                set_tooltip_text: Some("Créer un nouveau modèle de périodicité"),
                connect_clicked => PickerInput::NewClicked,
                adw::ButtonContent {
                    set_icon_name: "list-add-symbolic",
                    set_label: "Nouveau",
                },
            },
            adw::ActionRow {
                set_use_markup: false,
                set_activatable: false,
                set_title: "Modèle à utiliser",
                #[watch]
                set_subtitle: &model.selected_subtitle(),
                add_suffix = &gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 4,
                    set_valign: gtk::Align::Center,
                    gtk::DropDown {
                        set_valign: gtk::Align::Center,
                        #[track(model.should_redraw)]
                        #[block_signal(selected_handler)]
                        set_model: Some(&model.generate_model()),
                        #[track(model.should_redraw)]
                        #[block_signal(selected_handler)]
                        set_selected: model.selected_index,
                        connect_selected_notify[sender] => move |widget| {
                            sender.input(PickerInput::DropdownChanged(widget.selected()));
                        } @selected_handler,
                    },
                    gtk::Button {
                        set_icon_name: "document-edit-symbolic",
                        add_css_class: "flat",
                        add_css_class: "circular",
                        set_valign: gtk::Align::Center,
                        #[watch]
                        set_sensitive: model.selected_id.is_some(),
                        #[watch]
                        set_tooltip_text: Some(model.edit_tooltip()),
                        connect_clicked => PickerInput::EditClicked,
                    },
                },
            },
        }
    }

    fn init(
        params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let dialog = dialog::Dialog::builder()
            .transient_for(&params.parent_window)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                dialog::DialogOutput::Accepted(week_pattern) => {
                    PickerInput::DialogAccepted(week_pattern)
                }
                dialog::DialogOutput::PresentParent => PickerInput::DialogPresentParent,
            });

        let model = Picker {
            ctx: WeekPatternContext::default(),
            owner: None,
            ordered_week_patterns: Vec::new(),
            selected_id: None,
            selected_index: 0,
            should_redraw: false,
            pending_new_from_ids: None,
            dialog_reason: DialogReason::New,
            dialog,
        };

        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        self.should_redraw = false;
        match msg {
            PickerInput::Reset {
                ctx,
                selected,
                owner,
            } => {
                self.ctx = ctx;
                self.owner = owner;
                self.pending_new_from_ids = None;
                self.build_ordered_week_patterns();
                self.selected_id =
                    selected.filter(|id| self.ctx.week_patterns.week_pattern_map.contains(id));
                self.selected_index = self.id_to_index(self.selected_id);
                self.should_redraw = true;
            }
            PickerInput::RefreshContext(new_ctx) => {
                let prev_selected = self.selected_id;
                let prev_ordered = self.ordered_week_patterns.clone();

                self.ctx = new_ctx;
                self.build_ordered_week_patterns();

                if let Some(old_ids) = self.pending_new_from_ids.take() {
                    let newly_added = self
                        .ctx
                        .week_patterns
                        .week_pattern_map
                        .keys()
                        .find(|id| !old_ids.contains(id));
                    if let Some(new_id) = newly_added {
                        self.selected_id = Some(new_id);
                    }
                }

                // Reconcile if the selected pattern was deleted externally.
                if let Some(sel) = self.selected_id
                    && !self.ctx.week_patterns.week_pattern_map.contains(&sel)
                {
                    self.selected_id = None;
                }

                let new_index = self.id_to_index(self.selected_id);
                if self.ordered_week_patterns != prev_ordered || self.selected_index != new_index {
                    self.selected_index = new_index;
                    self.should_redraw = true;
                }

                if self.selected_id != prev_selected {
                    sender
                        .output(PickerOutput::SelectionChanged(self.selected_id))
                        .unwrap();
                }
            }
            PickerInput::DropdownChanged(selected) => {
                if selected == gtk::INVALID_LIST_POSITION {
                    return;
                }
                let new_id = self.index_to_id(selected);
                if new_id == self.selected_id && selected == self.selected_index {
                    return;
                }
                self.selected_index = selected;
                self.selected_id = new_id;
                sender
                    .output(PickerOutput::SelectionChanged(self.selected_id))
                    .unwrap();
            }
            PickerInput::NewClicked => {
                self.dialog_reason = DialogReason::New;
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show {
                        periods: self.ctx.periods.clone(),
                        weeks: self.ctx.weeks.clone(),
                        week_pattern: collomatique_state_colloscopes::week_patterns::WeekPattern {
                            name: "Nouveau modèle".into(),
                            excluded_weeks: BTreeSet::new(),
                        },
                        usage_warning: None,
                    })
                    .unwrap();
            }
            PickerInput::EditClicked => {
                let Some(id) = self.selected_id else {
                    return;
                };
                let Some(pattern) = self.ctx.week_patterns.week_pattern_map.get(&id) else {
                    return;
                };
                self.dialog_reason = DialogReason::Edit(id);
                let usage_warning = self.ctx.format_usage_warning(id, self.owner);
                self.dialog
                    .sender()
                    .send(dialog::DialogInput::Show {
                        periods: self.ctx.periods.clone(),
                        weeks: self.ctx.weeks.clone(),
                        week_pattern: pattern.clone(),
                        usage_warning,
                    })
                    .unwrap();
            }
            PickerInput::DialogAccepted(week_pattern) => match self.dialog_reason {
                DialogReason::New => {
                    self.pending_new_from_ids =
                        Some(self.ctx.week_patterns.week_pattern_map.keys().collect());
                    sender
                        .output(PickerOutput::WeekPatternOp(
                            WeekPatternsUpdateOp::AddNewWeekPattern(week_pattern),
                        ))
                        .unwrap();
                }
                DialogReason::Edit(id) => {
                    sender
                        .output(PickerOutput::WeekPatternOp(
                            WeekPatternsUpdateOp::UpdateWeekPattern(id, week_pattern),
                        ))
                        .unwrap();
                }
            },
            PickerInput::DialogPresentParent => {
                sender.output(PickerOutput::PresentParent).unwrap();
            }
        }
    }
}
