use std::path::PathBuf;

use collomatique_sheets::Sheet;
use gtk::prelude::{ButtonExt, GtkWindowExt, WidgetExt};
use relm4::prelude::ComponentController;
use relm4::{Component, ComponentParts, ComponentSender, Controller, SimpleComponent};
use relm4::{adw, gtk};

use super::DocumentPayload;
use super::config_panel::{ConfigPanel, ConfigPanelInput, ConfigPanelOutput};
use super::model::ImportPlan;
use crate::widgets::sheet_params::{self, SheetReadParams};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssistantStep {
    SheetParams,
    Config,
}

impl AssistantStep {
    fn stack_name(self) -> &'static str {
        match self {
            AssistantStep::SheetParams => "sheet_params",
            AssistantStep::Config => "config_panel",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            AssistantStep::SheetParams => "Étape 1 / 3 — Paramètres de lecture",
            AssistantStep::Config => "Étape 2 / 3 — Configuration de l'importation",
        }
    }
}

/// Modal multi-step Import Assistant window.
///
/// Modal: the document being imported into must not move under the assistant.
pub struct Window {
    hidden: bool,
    move_front: bool,
    /// The file being imported, shown in the window title.
    path: Option<PathBuf>,
    step: AssistantStep,

    /// Whether Panel 1 currently yields at least one row to import.
    can_continue_step1: bool,
    /// Whether Panel 2 has zero validation errors.
    can_continue_step2: bool,
    /// Whether Panel 2 currently has at least one configured step.
    config_has_steps: bool,

    /// Read parameters captured when leaving Panel 1 (used when generating the
    /// final script in Panel 3).
    last_read_params: Option<SheetReadParams>,

    params: Controller<sheet_params::Widget>,
    config_panel: Controller<ConfigPanel>,
}

#[derive(Debug)]
pub enum WindowInput {
    Show {
        path: PathBuf,
        payload: DocumentPayload,
    },
    Cancel,
    Back,
    Next,
    PresentSelf,

    SheetParamsValidity(bool),
    SheetParamsFinished {
        sheet: Sheet,
        params: SheetReadParams,
    },
    ConfigValidity {
        can_continue: bool,
        has_steps: bool,
    },
    PlanReady(ImportPlan),
}

#[derive(Debug)]
pub enum WindowOutput {
    /// The assistant just closed: whoever owns the window underneath should
    /// bring it back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl Window {
    fn generate_title(&self) -> String {
        match &self.path {
            Some(path) => format!(
                "Assistant d'importation — {}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
            None => String::from("Assistant d'importation"),
        }
    }

    fn can_advance(&self) -> bool {
        match self.step {
            AssistantStep::SheetParams => self.can_continue_step1,
            AssistantStep::Config => self.can_continue_step2,
        }
    }

    fn next_tooltip(&self) -> Option<&'static str> {
        match self.step {
            AssistantStep::SheetParams => Some("Passer à la configuration de l'importation"),
            AssistantStep::Config => {
                if !self.can_continue_step2 {
                    Some("Corrigez les erreurs du plan avant de continuer")
                } else if !self.config_has_steps {
                    Some("Continuer avec un script modèle vide (aucune étape configurée)")
                } else {
                    Some("Générer le script Python")
                }
            }
        }
    }
}

#[relm4::component(pub)]
impl SimpleComponent for Window {
    type Init = ();

    type Input = WindowInput;
    type Output = WindowOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            // The assistant is not finished: it should not look like the rest
            // of the application.
            add_css_class: "devel",
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(&model.generate_title()),
            set_default_size: (920, 680),
            connect_close_request[sender] => move |_| {
                sender.input(WindowInput::Cancel);
                gtk::glib::Propagation::Stop
            },

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,

                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        #[watch]
                        set_title: &model.generate_title(),
                        #[watch]
                        set_subtitle: model.step.subtitle(),
                    },

                    // Panel 1: [Annuler]
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        #[watch]
                        set_visible: model.step == AssistantStep::SheetParams,
                        connect_clicked => WindowInput::Cancel,
                    },

                    // Panel 2: [Précédent] [✕]
                    pack_start = &gtk::Button {
                        set_label: "Précédent",
                        #[watch]
                        set_visible: model.step == AssistantStep::Config,
                        connect_clicked => WindowInput::Back,
                    },
                    pack_start = &gtk::Button {
                        set_icon_name: "window-close-symbolic",
                        set_tooltip_text: Some("Annuler"),
                        #[watch]
                        set_visible: model.step == AssistantStep::Config,
                        connect_clicked => WindowInput::Cancel,
                    },

                    // Panel 1 & Panel 2: [Suivant]
                    pack_end = &gtk::Button {
                        set_label: "Suivant",
                        add_css_class: "suggested-action",
                        #[watch]
                        set_sensitive: model.can_advance(),
                        #[watch]
                        set_tooltip_text: model.next_tooltip(),
                        connect_clicked => WindowInput::Next,
                    },
                },

                #[wrap(Some)]
                set_content = &gtk::Stack {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_transition_type: gtk::StackTransitionType::SlideLeftRight,
                    #[watch]
                    set_visible_child_name: model.step.stack_name(),

                    add_named[Some("sheet_params")] = model.params.widget(),
                    add_named[Some("config_panel")] = model.config_panel.widget(),
                },
            }
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let params =
            sheet_params::Widget::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    sheet_params::WidgetOutput::ValidityChanged(valid) => {
                        WindowInput::SheetParamsValidity(valid)
                    }
                    sheet_params::WidgetOutput::Finished { sheet, params } => {
                        WindowInput::SheetParamsFinished { sheet, params }
                    }
                });

        let config_panel =
            ConfigPanel::builder()
                .launch(root.clone())
                .forward(sender.input_sender(), |msg| match msg {
                    ConfigPanelOutput::ValidityChanged {
                        can_continue,
                        has_steps,
                    } => WindowInput::ConfigValidity {
                        can_continue,
                        has_steps,
                    },
                    ConfigPanelOutput::PlanReady(plan) => WindowInput::PlanReady(plan),
                    ConfigPanelOutput::PresentParent => WindowInput::PresentSelf,
                });

        let model = Window {
            hidden: true,
            move_front: false,
            path: None,
            step: AssistantStep::SheetParams,
            can_continue_step1: false,
            can_continue_step2: false,
            config_has_steps: false,
            last_read_params: None,
            params,
            config_panel,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        match msg {
            WindowInput::Show { path, payload } => {
                self.hidden = false;
                self.move_front = true;
                self.path = Some(path);
                self.step = AssistantStep::SheetParams;
                // Whether the fresh document reads is the widget's answer to
                // give, and it comes back as `SheetParamsValidity`.
                self.can_continue_step1 = false;
                self.can_continue_step2 = false;
                self.config_has_steps = false;
                self.last_read_params = None;
                self.config_panel.emit(ConfigPanelInput::Reset);
                self.params.emit(match payload {
                    DocumentPayload::Csv {
                        bytes,
                        guessed_encoding,
                    } => sheet_params::WidgetInput::LoadCsv {
                        bytes,
                        guessed: guessed_encoding,
                    },
                    DocumentPayload::Calc(payload) => sheet_params::WidgetInput::LoadCalc(payload),
                });
            }
            WindowInput::Cancel => {
                self.path = None;
                self.last_read_params = None;
                if !self.hidden {
                    self.hidden = true;
                    sender.output(WindowOutput::PresentParent).unwrap();
                }
            }
            WindowInput::Back => {
                if !self.hidden && self.step == AssistantStep::Config {
                    self.step = AssistantStep::SheetParams;
                }
            }
            WindowInput::Next => {
                if self.hidden {
                    return;
                }
                match self.step {
                    AssistantStep::SheetParams => {
                        if self.can_continue_step1 {
                            self.params.emit(sheet_params::WidgetInput::Finish);
                        }
                    }
                    AssistantStep::Config => {
                        if self.can_continue_step2 {
                            self.config_panel.emit(ConfigPanelInput::Finish);
                        }
                    }
                }
            }
            WindowInput::PresentSelf => {
                if !self.hidden {
                    self.move_front = true;
                }
            }
            WindowInput::SheetParamsValidity(valid) => {
                self.can_continue_step1 = valid;
            }
            WindowInput::SheetParamsFinished { sheet, params } => {
                self.last_read_params = Some(params);
                self.config_panel.emit(ConfigPanelInput::SetSheet(sheet));
                self.step = AssistantStep::Config;
            }
            WindowInput::ConfigValidity {
                can_continue,
                has_steps,
            } => {
                self.can_continue_step2 = can_continue;
                self.config_has_steps = has_steps;
            }
            WindowInput::PlanReady(plan) => {
                if let Some(path) = &self.path {
                    println!("Plan d'importation prêt pour : {}", path.display());
                }
                if let Some(params) = &self.last_read_params {
                    println!("Paramètres de lecture : {params:?}");
                }
                println!("{plan:#?}");
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
    }
}
