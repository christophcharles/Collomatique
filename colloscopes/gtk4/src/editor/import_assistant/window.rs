use std::path::PathBuf;

use collomatique_sheets::Sheet;
use gtk::prelude::{ButtonExt, GtkWindowExt, WidgetExt};
use relm4::prelude::ComponentController;
use relm4::{Component, ComponentParts, ComponentSender, Controller, SimpleComponent};
use relm4::{adw, gtk};

use super::DocumentPayload;
use super::cancel_dialog::{CancelDialog, CancelDialogInput, CancelDialogOutput};
use super::codegen;
use super::config_panel::{ConfigPanel, ConfigPanelInput, ConfigPanelOutput};
use super::model::ImportPlan;
use super::persistence::LoadedImportPlan;
use super::script_panel::{ScriptPanel, ScriptPanelInput, ScriptPanelOutput};
use crate::widgets::sheet_params::{self, SheetReadParams};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssistantPage {
    SheetParams,
    Config,
    Script,
}

impl AssistantPage {
    fn stack_name(self) -> &'static str {
        match self {
            AssistantPage::SheetParams => "sheet_params",
            AssistantPage::Config => "config_panel",
            AssistantPage::Script => "script_panel",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            AssistantPage::SheetParams => "Étape 1/3 : Lecture du fichier",
            AssistantPage::Config => "Étape 2/3 : Configuration de l'import",
            AssistantPage::Script => "Étape 3/3 : Script Python généré",
        }
    }
}

/// Modal 3-step Import Assistant window.
///
/// Modal: the document being imported into must not move under the assistant.
pub struct Window {
    hidden: bool,
    move_front: bool,
    /// The file being imported, shown in the window title.
    path: Option<PathBuf>,
    page: AssistantPage,

    /// Whether Panel 1 currently yields at least one row to import.
    can_continue_step1: bool,
    /// Whether Panel 2 has zero validation errors.
    can_continue_step2: bool,
    /// Whether Panel 2 currently has at least one configured step.
    config_has_steps: bool,

    /// Active sheet captured when leaving Panel 1 (used when generating the
    /// final script in Panel 3).
    last_sheet: Option<Sheet>,
    /// Read parameters captured when leaving Panel 1 (used when generating the
    /// final script in Panel 3).
    last_read_params: Option<SheetReadParams>,
    /// Defensive error message shown in an `adw::Banner` if script generation
    /// fails unexpectedly.
    codegen_error: Option<String>,
    /// Optional embedded plan waiting to be bound against the sheet once the
    /// user advances from Panel 1 to Panel 2.
    pending_initial_plan: Option<Box<LoadedImportPlan>>,
    /// Non-blocking warning banner shown on Panel 2 when the reopened script's
    /// Python code was manually modified after generation.
    python_diverged_banner: bool,

    params: Controller<sheet_params::Widget>,
    config_panel: Controller<ConfigPanel>,
    script_panel: Controller<ScriptPanel>,
    cancel_dialog: Controller<CancelDialog>,
}

#[derive(Debug)]
pub enum WindowInput {
    Show {
        path: PathBuf,
        payload: DocumentPayload,
        initial_plan: Option<Box<LoadedImportPlan>>,
    },
    RequestCancel,
    ConfirmCancel,
    Back,
    Next,
    Execute,
    DismissCodegenError,
    DismissPythonDivergedBanner,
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

    ExecuteScript {
        name: String,
        script: String,
        args: Vec<String>,
    },
}

#[derive(Debug)]
pub enum WindowOutput {
    /// The assistant just closed: whoever owns the window underneath should
    /// bring it back to the front, because Windows will not do it on its own.
    PresentParent,
    /// The user confirmed execution of the generated Python script.
    RunGeneratedScript {
        name: String,
        script: String,
        args: Vec<String>,
    },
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
        match self.page {
            AssistantPage::SheetParams => self.can_continue_step1,
            AssistantPage::Config => self.can_continue_step2,
            AssistantPage::Script => false,
        }
    }

    fn next_tooltip(&self) -> Option<&'static str> {
        match self.page {
            AssistantPage::SheetParams => Some("Passer à la configuration de l'importation"),
            AssistantPage::Config => {
                if !self.can_continue_step2 {
                    Some("Corrigez les erreurs du plan avant de continuer")
                } else if !self.config_has_steps {
                    Some("Continuer avec un script modèle vide (aucune étape configurée)")
                } else {
                    Some("Générer le script Python")
                }
            }
            AssistantPage::Script => None,
        }
    }

    fn reset_session(&mut self) {
        self.path = None;
        self.page = AssistantPage::SheetParams;
        self.can_continue_step1 = false;
        self.can_continue_step2 = false;
        self.config_has_steps = false;
        self.last_sheet = None;
        self.last_read_params = None;
        self.codegen_error = None;
        self.pending_initial_plan = None;
        self.python_diverged_banner = false;
        self.config_panel.emit(ConfigPanelInput::Reset);
        self.script_panel.emit(ScriptPanelInput::Reset);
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
            // The assistant is not finished: keep the devel headerbar style
            // while the feature is still evolving.
            add_css_class: "devel",
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(&model.generate_title()),
            set_default_size: (920, 680),
            connect_close_request[sender] => move |_| {
                sender.input(WindowInput::RequestCancel);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(WindowInput::RequestCancel);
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
                        set_title: &model.generate_title(),
                        #[watch]
                        set_subtitle: model.page.subtitle(),
                    },

                    // Panel 1: [Annuler]
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        #[watch]
                        set_visible: model.page == AssistantPage::SheetParams,
                        connect_clicked => WindowInput::RequestCancel,
                    },

                    // Panel 2 & Panel 3: [Précédent] [✕]
                    pack_start = &gtk::Button {
                        set_label: "Précédent",
                        #[watch]
                        set_visible: model.page != AssistantPage::SheetParams,
                        connect_clicked => WindowInput::Back,
                    },
                    pack_start = &gtk::Button {
                        set_icon_name: "window-close-symbolic",
                        set_tooltip_text: Some("Annuler"),
                        #[watch]
                        set_visible: model.page != AssistantPage::SheetParams,
                        connect_clicked => WindowInput::RequestCancel,
                    },

                    // Panel 1 & Panel 2: [Suivant]
                    pack_end = &gtk::Button {
                        set_label: "Suivant",
                        add_css_class: "suggested-action",
                        #[watch]
                        set_visible: model.page != AssistantPage::Script,
                        #[watch]
                        set_sensitive: model.can_advance(),
                        #[watch]
                        set_tooltip_text: model.next_tooltip(),
                        connect_clicked => WindowInput::Next,
                    },

                    // Panel 3: [Exécuter]
                    pack_end = &gtk::Button {
                        set_label: "Exécuter",
                        add_css_class: "suggested-action",
                        set_tooltip_text: Some("Exécuter le script Python sur le colloscope"),
                        #[watch]
                        set_visible: model.page == AssistantPage::Script,
                        connect_clicked => WindowInput::Execute,
                    },
                },

                add_top_bar = &adw::Banner {
                    set_use_markup: false,
                    #[watch]
                    set_revealed: model.codegen_error.is_some(),
                    #[watch]
                    set_title: model.codegen_error.as_deref().unwrap_or(""),
                    #[watch]
                    set_tooltip_text: model.codegen_error.as_deref(),
                    set_button_label: Some("Fermer"),
                    connect_button_clicked => WindowInput::DismissCodegenError,
                },

                add_top_bar = &adw::Banner {
                    set_use_markup: false,
                    #[watch]
                    set_revealed: model.python_diverged_banner && model.page == AssistantPage::Config,
                    set_title: "Le code Python de ce script a été modifié manuellement : le modèle embarqué ne reflète plus exactement son comportement actuel.",
                    set_tooltip_text: Some("Le code Python de ce script a été modifié manuellement : le modèle embarqué ne reflète plus exactement son comportement actuel."),
                    set_button_label: Some("Fermer"),
                    connect_button_clicked => WindowInput::DismissPythonDivergedBanner,
                },

                #[wrap(Some)]
                #[name(page_stack)]
                set_content = &gtk::Stack {
                    set_hexpand: true,
                    set_vexpand: true,
                    set_transition_type: gtk::StackTransitionType::SlideLeftRight,

                    add_named[Some("sheet_params")] = model.params.widget(),
                    add_named[Some("config_panel")] = model.config_panel.widget(),
                    add_named[Some("script_panel")] = model.script_panel.widget(),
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

        let script_panel =
            ScriptPanel::builder()
                .launch(())
                .forward(sender.input_sender(), |msg| match msg {
                    ScriptPanelOutput::ExecuteScript { name, script, args } => {
                        WindowInput::ExecuteScript { name, script, args }
                    }
                });

        let cancel_dialog = CancelDialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                CancelDialogOutput::ConfirmCancel => WindowInput::ConfirmCancel,
                CancelDialogOutput::KeepEditing => WindowInput::PresentSelf,
            });

        let model = Window {
            hidden: true,
            move_front: false,
            path: None,
            page: AssistantPage::SheetParams,
            can_continue_step1: false,
            can_continue_step2: false,
            config_has_steps: false,
            last_sheet: None,
            last_read_params: None,
            codegen_error: None,
            pending_initial_plan: None,
            python_diverged_banner: false,
            params,
            config_panel,
            script_panel,
            cancel_dialog,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        match msg {
            WindowInput::Show {
                path,
                payload,
                initial_plan,
            } => {
                self.reset_session();
                self.hidden = false;
                self.move_front = true;
                self.path = Some(path);
                self.pending_initial_plan = initial_plan;
                // Whether the fresh document reads is the widget's answer to
                // give, and it comes back as `SheetParamsValidity`.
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
            WindowInput::RequestCancel => {
                if self.hidden {
                    return;
                }
                if self.config_has_steps {
                    self.cancel_dialog.emit(CancelDialogInput::Show);
                } else {
                    sender.input(WindowInput::ConfirmCancel);
                }
            }
            WindowInput::ConfirmCancel => {
                self.reset_session();
                if !self.hidden {
                    self.hidden = true;
                    sender.output(WindowOutput::PresentParent).unwrap();
                }
            }
            WindowInput::Back => {
                if self.hidden {
                    return;
                }
                self.codegen_error = None;
                match self.page {
                    AssistantPage::SheetParams => {}
                    AssistantPage::Config => {
                        self.page = AssistantPage::SheetParams;
                    }
                    AssistantPage::Script => {
                        self.page = AssistantPage::Config;
                    }
                }
            }
            WindowInput::Next => {
                if self.hidden {
                    return;
                }
                match self.page {
                    AssistantPage::SheetParams => {
                        if self.can_continue_step1 {
                            self.params.emit(sheet_params::WidgetInput::Finish);
                        }
                    }
                    AssistantPage::Config => {
                        if self.can_continue_step2 {
                            self.codegen_error = None;
                            self.config_panel.emit(ConfigPanelInput::Finish);
                        }
                    }
                    AssistantPage::Script => {}
                }
            }
            WindowInput::Execute => {
                if !self.hidden && self.page == AssistantPage::Script {
                    self.script_panel.emit(ScriptPanelInput::RequestExecute);
                }
            }
            WindowInput::DismissCodegenError => {
                self.codegen_error = None;
            }
            WindowInput::DismissPythonDivergedBanner => {
                self.python_diverged_banner = false;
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
                if self.hidden || self.page != AssistantPage::SheetParams {
                    return;
                }
                self.codegen_error = None;
                self.last_sheet = Some(sheet.clone());
                self.last_read_params = Some(params);
                if let Some(loaded) = self.pending_initial_plan.take() {
                    self.python_diverged_banner = loaded.python_diverged;
                    let bound_plan = loaded.to_bound_plan(&sheet);
                    self.config_panel.emit(ConfigPanelInput::LoadPlan {
                        sheet,
                        plan: bound_plan,
                    });
                } else {
                    self.config_panel.emit(ConfigPanelInput::SetSheet(sheet));
                }
                self.page = AssistantPage::Config;
            }
            WindowInput::ConfigValidity {
                can_continue,
                has_steps,
            } => {
                self.can_continue_step2 = can_continue;
                self.config_has_steps = has_steps;
                self.codegen_error = None;
            }
            WindowInput::PlanReady(plan) => {
                if self.hidden || self.page != AssistantPage::Config {
                    return;
                }
                let (Some(sheet), Some(read_params), Some(path)) = (
                    self.last_sheet.as_ref(),
                    self.last_read_params.as_ref(),
                    self.path.as_ref(),
                ) else {
                    self.codegen_error = Some(String::from(
                        "Impossible de générer le script : état interne incomplet.",
                    ));
                    return;
                };

                match codegen::generate_script(&plan, sheet, read_params) {
                    Ok(script) => {
                        self.codegen_error = None;
                        let args = read_params.to_cli_args(path, true);
                        let trimmed = plan.transaction_label.trim();
                        let script_name = if trimmed.is_empty() {
                            String::from("Import")
                        } else {
                            trimmed.to_string()
                        };
                        self.script_panel.emit(ScriptPanelInput::SetScript {
                            script,
                            args,
                            script_name,
                        });
                        self.page = AssistantPage::Script;
                    }
                    Err(err) => {
                        let msg = err
                            .to_string()
                            .lines()
                            .map(str::trim)
                            .filter(|line| !line.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ");
                        self.codegen_error = Some(msg);
                    }
                }
            }
            WindowInput::ExecuteScript { name, script, args } => {
                if self.hidden {
                    return;
                }
                self.reset_session();
                self.hidden = true;
                sender.output(WindowOutput::PresentParent).unwrap();
                sender
                    .output(WindowOutput::RunGeneratedScript { name, script, args })
                    .unwrap();
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        let target_page = self.page.stack_name();
        if widgets.page_stack.visible_child_name().as_deref() != Some(target_page) {
            widgets.page_stack.set_visible_child_name(target_page);
        }
        if self.move_front {
            widgets.root_window.present();
        }
    }
}
