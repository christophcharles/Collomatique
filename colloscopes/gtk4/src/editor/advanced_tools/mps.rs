//! The MPS export, from the click in the *Outils avancés* panel down to the file on disk:
//! configure the model, choose the file, build the configured IR, lower directly to ILP, and write
//! it.
//!
//! Nothing here is visible. The component owns no widget of its own — its root is an
//! unattached, invisible box — and only sequences the [`config_dialog`] and the file
//! chooser before running the IR build and MPS export off the main thread. It is a component
//! rather than a handful of panel messages because it has to own the dialog controller, which a
//! relm4 `Worker` (running off the main thread) cannot do.
//!
//! [`config_dialog`]: crate::editor::build_model::config_dialog

pub mod checker_extension;

use std::path::PathBuf;

use gtk::prelude::WidgetExt;
use relm4::gtk;
use relm4::{Component, ComponentController, ComponentParts, ComponentSender, Controller};

use collomatique_constraints_colloscopes::SolveConfig;
use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;

use crate::editor::build_model::config_dialog;
use crate::editor::diagnostics;
use crate::tools::open_save::{self, DefaultSaveFile, ParentWindowHandle};

use checker_extension::MpsExportOptions;

/// The model-configuration dialog instantiated for the export path: its extension slot holds the
/// full/checker toggles, so the dialog hands back an [`MpsExportOptions`] alongside the
/// [`SolveConfig`].
type ConfigDialog = config_dialog::Dialog<checker_extension::Extension>;

/// Where the export in flight stands. Each step hands the next one what it still needs; there is
/// never more than one interactive step in flight, because both dialogs are modal.
enum Pending {
    /// The configuration dialog is up.
    Configuring {
        colloscope: Colloscope,
        default_file: DefaultSaveFile,
    },
    /// The configuration is settled and the file chooser is up.
    ChoosingFile {
        colloscope: Colloscope,
        /// The parameters the configuration was validated against.
        params: Box<Parameters>,
    },
}

pub struct Workflow {
    /// The widget the file chooser resolves its parent window from.
    parent: gtk::Widget,
    /// Remembered across exports so a second export reopens where the first one left off, and
    /// dropped back to the defaults when another document is loaded. Kept apart from the
    /// colloscope panel's own solve configuration: the two answer different questions.
    config: SolveConfig,
    options: MpsExportOptions,
    pending: Option<Pending>,
    config_dialog: Controller<ConfigDialog>,
}

#[derive(Debug)]
pub enum WorkflowInput {
    /// Start an export from the document as it stands, snapshot taken by the editor at click
    /// time. The rest of the flow works off this snapshot, so later edits cannot change what is
    /// written.
    Start {
        params: Parameters,
        colloscope: Colloscope,
        default_file: DefaultSaveFile,
    },
    ConfigAccepted(SolveConfig, MpsExportOptions, Parameters),
    ConfigCancelled,
    /// One of this component's dialogs just closed: the window underneath must come back to the
    /// front.
    PresentParent,
    /// Another document was loaded: forget the configuration remembered from the previous one.
    Reset,
}

#[derive(Debug)]
pub enum WorkflowOutput {
    /// The file is chosen; the configured IR is being built, lowered to ILP, and written to disk.
    Writing(PathBuf),
    Successful(PathBuf),
    Failed(PathBuf, String),
    /// A dialog of this component just closed: the window underneath should be brought back to
    /// the front, because Windows will not do it on its own.
    PresentParent,
}

#[derive(Debug)]
pub enum WorkflowCommandOutput {
    /// The file chooser answered: `None` when it was dismissed.
    FileChosen(Option<PathBuf>),
    /// The off-thread IR build, ILP lowering, and MPS write finished.
    Written(PathBuf, Result<(), String>),
}

#[relm4::component(pub)]
impl Component for Workflow {
    type Init = gtk::Widget;

    type Input = WorkflowInput;
    type Output = WorkflowOutput;
    type CommandOutput = WorkflowCommandOutput;

    view! {
        // Never attached to anything: this component exists for its dialogs alone.
        #[root]
        gtk::Box {
            set_visible: false,
        }
    }

    fn init(
        parent: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        // `parent` is the advanced-tools panel, not a window: relm4 resolves the toplevel late,
        // once the widget tree is built, which is how every other dialog here gets its parent.
        let config_dialog = ConfigDialog::builder()
            .transient_for(&parent)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                config_dialog::DialogOutput::Accepted(config, options, params) => {
                    WorkflowInput::ConfigAccepted(config, options, params)
                }
                config_dialog::DialogOutput::Cancelled => WorkflowInput::ConfigCancelled,
                config_dialog::DialogOutput::PresentParent => WorkflowInput::PresentParent,
            });

        let model = Workflow {
            parent,
            config: SolveConfig::default(),
            options: MpsExportOptions::default(),
            pending: None,
            config_dialog,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match msg {
            WorkflowInput::Start {
                params,
                colloscope,
                default_file,
            } => {
                self.pending = Some(Pending::Configuring {
                    colloscope: colloscope.clone(),
                    default_file,
                });
                self.config_dialog
                    .sender()
                    .send(config_dialog::DialogInput::Show(
                        self.config.clone(),
                        self.options,
                        params,
                        colloscope,
                    ))
                    .unwrap();
            }
            WorkflowInput::ConfigAccepted(config, options, params) => {
                // Remembered for the next export, and used for this one.
                self.config = config;
                self.options = options;

                let Some(Pending::Configuring {
                    colloscope,
                    default_file,
                }) = self.pending.take()
                else {
                    return;
                };
                self.pending = Some(Pending::ChoosingFile {
                    colloscope,
                    params: Box::new(params),
                });

                let parent = ParentWindowHandle::from_widget(&self.parent);
                sender.oneshot_command(async move {
                    WorkflowCommandOutput::FileChosen(
                        open_save::save_mps_dialog(parent, default_file).await,
                    )
                });
            }
            WorkflowInput::ConfigCancelled => {
                // The export was abandoned before anything was written.
                self.pending = None;
            }
            WorkflowInput::PresentParent => {
                sender.output(WorkflowOutput::PresentParent).unwrap();
            }
            WorkflowInput::Reset => {
                self.config = SolveConfig::default();
                self.options = MpsExportOptions::default();
            }
        }
    }

    fn update_cmd(
        &mut self,
        msg: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match msg {
            WorkflowCommandOutput::FileChosen(None) => {
                self.pending = None;
            }
            WorkflowCommandOutput::FileChosen(Some(path)) => {
                let Some(Pending::ChoosingFile { colloscope, params }) = self.pending.take() else {
                    return;
                };
                let config = self.config.clone();
                let checker = self.options.checker;
                sender
                    .output(WorkflowOutput::Writing(path.clone()))
                    .unwrap();
                sender.spawn_oneshot_command(move || {
                    let inner = collomatique_state_colloscopes::InnerData {
                        params: *params,
                        colloscope,
                        ..Default::default()
                    };
                    let result = config.build_ir(&inner, &mut |_| {}).and_then(|ir| {
                        diagnostics::export_ir_to_mps(&ir, checker, &path)
                            .map_err(|e| e.to_string())
                    });
                    WorkflowCommandOutput::Written(path, result)
                });
            }
            WorkflowCommandOutput::Written(path, Ok(())) => {
                sender.output(WorkflowOutput::Successful(path)).unwrap();
            }
            WorkflowCommandOutput::Written(path, Err(error)) => {
                sender.output(WorkflowOutput::Failed(path, error)).unwrap();
            }
        }
    }
}
