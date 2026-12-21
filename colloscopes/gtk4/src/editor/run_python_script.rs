use collomatique_rpc::{CmdMsg, ResultMsg};
use collomatique_rpc_colloscopes::{
    AppAnswerMsg, AppCmdMsg, AppInitMsg, ColloCmdMsg, ColloInitMsg, ColloProtocol, ColloResultMsg,
};
use collomatique_state::traits::Manager;
use gtk::prelude::{AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::factory::FactoryVecDeque;
use relm4::{Component, ComponentController, adw, gtk};
use relm4::{ComponentParts, ComponentSender, Controller};

use collomatique_ops::Desc;
use collomatique_state::{AppSession, AppState};
use collomatique_state_colloscopes::Data;

use crate::widgets::debug_view::{DebugView, DebugViewInput};
use collomatique_subprocesses::{EngineExe, SendError, Worker, WorkerEvent};
use std::path::PathBuf;

mod error_dialog;
mod error_display;
mod warning_running;

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    path: PathBuf,
    script: String,
    args: Vec<String>,
    end_with_error: bool,
    debug_view: Controller<DebugView>,
    worker: Option<Worker<ColloProtocol>>,
    error_dialog: Controller<error_dialog::Dialog>,
    warning_running: Controller<warning_running::Dialog>,
    errors: FactoryVecDeque<error_display::Entry>,
    adjust_scrolling: bool,
    app_session: Option<AppSession<AppState<Data, Desc>, Desc>>,
}

#[derive(Debug)]
pub enum DialogInput {
    Run {
        path: PathBuf,
        script: String,
        args: Vec<String>,
        app_state: AppState<Data, Desc>,
    },
    CancelRequest,
    Accept,

    Cancel,
    Echo(String),
    ProcessFinished,
    Cmd(Result<ColloCmdMsg, collomatique_rpc::RpcDecodeError>),
    Error(String),
    /// One of this window's own dialogs just closed: bring this window back to
    /// the front.
    Present,
}

#[derive(Debug)]
pub enum DialogCmdOutput {
    AdjustScrolling,
}

#[derive(Debug)]
pub enum DialogOutput {
    NewData(AppState<Data, Desc>),
    /// This window just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[relm4::component(pub)]
impl Component for Dialog {
    type Init = ();

    type Input = DialogInput;
    type Output = DialogOutput;
    type CommandOutput = DialogCmdOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_default_size: (700, 500),
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Exécution du script Python"),
            add_css_class: "devel",
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::CancelRequest);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(DialogInput::CancelRequest);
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
                        set_title: "Exécution du script Python",
                    },
                    pack_start = &gtk::Button {
                        #[watch]
                        set_label: if model.worker.is_none() && !model.has_modifications() {
                            "Fermer"
                        } else {
                            "Annuler"
                        },
                        connect_clicked => DialogInput::CancelRequest,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider les modifications",
                        #[watch]
                        set_sensitive: model.worker.is_none() && model.has_modifications(),
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Accept,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_hexpand: true,
                        set_vexpand: true,
                        set_margin_top: 16,
                        set_margin_bottom: 12,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        set_spacing: 12,

                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_halign: gtk::Align::Center,
                            set_valign: gtk::Align::Center,
                            set_spacing: 12,
                            set_margin_top: 4,
                            set_margin_bottom: 4,
                            #[watch]
                            set_visible: model.worker.is_some(),
                            adw::Spinner {
                                set_size_request: (24, 24),
                            },
                            gtk::Label {
                                add_css_class: "title-4",
                                set_label: "Exécution en cours…",
                            },
                        },
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_halign: gtk::Align::Center,
                            set_valign: gtk::Align::Center,
                            set_spacing: 12,
                            set_margin_top: 4,
                            set_margin_bottom: 4,
                            #[watch]
                            set_visible: model.worker.is_none() && !model.end_with_error && model.has_modifications(),
                            gtk::Image::from_icon_name("object-select-symbolic") {
                                set_pixel_size: 24,
                                add_css_class: "success",
                            },
                            gtk::Label {
                                add_css_class: "title-4",
                                add_css_class: "success",
                                set_label: "Exécution terminée",
                            },
                        },
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_halign: gtk::Align::Center,
                            set_valign: gtk::Align::Center,
                            set_spacing: 12,
                            set_margin_top: 4,
                            set_margin_bottom: 4,
                            #[watch]
                            set_visible: model.worker.is_none() && !model.end_with_error && !model.has_modifications(),
                            gtk::Image::from_icon_name("dialog-warning-symbolic") {
                                set_pixel_size: 24,
                                add_css_class: "warning",
                            },
                            gtk::Label {
                                add_css_class: "title-4",
                                add_css_class: "warning",
                                set_label: "Aucune modification effectuée",
                            },
                        },
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_halign: gtk::Align::Center,
                            set_valign: gtk::Align::Center,
                            set_spacing: 12,
                            set_margin_top: 4,
                            set_margin_bottom: 4,
                            #[watch]
                            set_visible: model.worker.is_none() && model.end_with_error,
                            gtk::Image::from_icon_name("dialog-error-symbolic") {
                                set_pixel_size: 24,
                                add_css_class: "error",
                            },
                            gtk::Label {
                                add_css_class: "title-4",
                                add_css_class: "error",
                                set_label: "Erreur pendant l'exécution",
                            },
                        },

                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 6,
                            #[watch]
                            set_visible: !model.errors.is_empty(),
                            gtk::Label {
                                set_halign: gtk::Align::Start,
                                add_css_class: "heading",
                                set_label: "Erreurs de communication avec le sous-processus",
                            },
                            #[name(scrolled_window)]
                            gtk::ScrolledWindow {
                                set_hexpand: true,
                                set_propagate_natural_height: true,
                                set_max_content_height: 150,
                                set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                                #[local_ref]
                                errors_listbox -> gtk::ListBox {
                                    set_hexpand: true,
                                    add_css_class: "boxed-list",
                                    set_selection_mode: gtk::SelectionMode::None,
                                }
                            },
                        },

                        gtk::Box {
                            set_hexpand: true,
                            set_vexpand: true,
                            set_orientation: gtk::Orientation::Vertical,
                            set_spacing: 6,
                            gtk::Label {
                                set_halign: gtk::Align::Start,
                                add_css_class: "heading",
                                set_label: "Sortie du script",
                            },
                            append = model.debug_view.widget(),
                        },
                    },

                    gtk::Separator {
                        set_orientation: gtk::Orientation::Horizontal,
                    },
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 4,
                        set_margin_top: 8,
                        set_margin_bottom: 10,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_ellipsize: gtk::pango::EllipsizeMode::Middle,
                            #[watch]
                            set_label: &model.path.to_string_lossy(),
                            #[watch]
                            set_tooltip_text: Some(&model.path.to_string_lossy()),
                        },
                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            add_css_class: "monospace",
                            set_use_markup: false,
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_wrap: true,
                            set_wrap_mode: gtk::pango::WrapMode::Char,
                            set_selectable: true,
                            #[watch]
                            set_visible: !model.args.is_empty(),
                            #[watch]
                            set_label: &format_args_label(&model.args),
                        },
                    },
                }
            }
        }
    }

    fn init(
        _: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let error_dialog = error_dialog::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                error_dialog::DialogOutput::PresentParent => DialogInput::Present,
            });

        let warning_running = warning_running::Dialog::builder()
            .transient_for(&root)
            .launch(())
            .forward(sender.input_sender(), |msg| match msg {
                warning_running::DialogOutput::Accept => DialogInput::Cancel,
                warning_running::DialogOutput::PresentParent => DialogInput::Present,
            });

        let debug_view = DebugView::builder().launch(None).detach();

        let errors = FactoryVecDeque::builder()
            .launch(gtk::ListBox::default())
            .detach();

        let model = Dialog {
            hidden: true,
            move_front: false,
            path: PathBuf::new(),
            script: String::new(),
            args: Vec::new(),
            end_with_error: false,
            debug_view,
            worker: None,
            error_dialog,
            warning_running,
            errors,
            adjust_scrolling: false,
            app_session: None,
        };

        let errors_listbox = model.errors.widget();

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        self.adjust_scrolling = false;
        self.move_front = false;
        match msg {
            DialogInput::Run {
                path,
                script,
                args,
                app_state,
            } => {
                self.hidden = false;
                self.move_front = true;
                self.path = path;
                self.script = script;
                self.args = args;
                self.app_session = Some(AppSession::new(app_state));
                self.errors.guard().clear();
                self.end_with_error = false;
                self.debug_view.emit(DebugViewInput::Clear);

                let input = sender.input_sender().clone();
                let callback = move |event: WorkerEvent<ColloProtocol>| match event {
                    WorkerEvent::LogLine(line) => {
                        input.emit(DialogInput::Echo(line));
                    }
                    WorkerEvent::RpcCommand(cmd) => {
                        input.emit(DialogInput::Cmd(cmd));
                    }
                    WorkerEvent::GracefulExit | WorkerEvent::ProcessExited(_) => {
                        input.emit(DialogInput::ProcessFinished);
                    }
                    WorkerEvent::Error(e) => {
                        input.emit(DialogInput::Error(e.to_string()));
                    }
                };

                let spawn_result = Worker::spawn(
                    &EngineExe::Current,
                    ColloInitMsg::App(AppInitMsg::RunPythonScript {
                        script: self.script.clone(),
                        script_name: self.path.to_string_lossy().into_owned(),
                        args: self.args.clone(),
                    }),
                    callback,
                );

                match spawn_result {
                    Ok(worker) => self.worker = Some(worker),
                    Err(e) => {
                        self.end_with_error = true;
                        self.error_dialog
                            .sender()
                            .send(error_dialog::DialogInput::Show(e.to_string()))
                            .unwrap();
                    }
                }
            }
            DialogInput::CancelRequest => {
                if self.worker.is_some() {
                    self.warning_running
                        .sender()
                        .send(warning_running::DialogInput::Show)
                        .unwrap();
                } else {
                    sender.input(DialogInput::Cancel);
                }
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
                // Dropping the worker kills the subprocess if it is still running.
                self.worker = None;
            }
            DialogInput::Echo(line) => {
                self.debug_view.emit(DebugViewInput::Append(line));
            }
            DialogInput::Cmd(cmd) => match cmd {
                Ok(cmd_msg) => match cmd_msg {
                    CmdMsg::App(AppCmdMsg::GetData) => {
                        let data = self
                            .app_session
                            .as_ref()
                            .expect("there should be some current state to accept")
                            .get_data();
                        self.send_response(ResultMsg::App(AppAnswerMsg::generate_data_msg(data)));
                    }
                    CmdMsg::App(AppCmdMsg::SetData(data_stream)) => {
                        let app_session = self
                            .app_session
                            .as_mut()
                            .expect("there should be some current state to accept");
                        let data: collomatique_state_colloscopes::Data = data_stream.into();
                        let op = collomatique_state_colloscopes::Op::GlobalUpdate(
                            data.into_inner_data(),
                        );
                        let desc = (
                            collomatique_ops::OpCategory::None,
                            String::from("Mise à jour globale"),
                        );
                        match collomatique_state::traits::Manager::apply(app_session, op, desc) {
                            Ok(_) => {
                                self.send_response(ResultMsg::Ack);
                            }
                            Err(e) => {
                                self.send_response(ResultMsg::GlobalError(e.to_string()));
                            }
                        }
                    }
                    CmdMsg::App(AppCmdMsg::ReadLine { .. })
                    | CmdMsg::App(AppCmdMsg::ReplaceData { .. }) => {
                        self.send_response(ResultMsg::GlobalError(String::from(
                            "cette commande n'est disponible que dans la console Python",
                        )));
                    }
                    CmdMsg::Solver(_) | CmdMsg::Strategy(_) => {}
                },
                Err(e) => {
                    if !e.payload().is_empty() {
                        self.add_error(sender, e.to_string());
                    }
                    self.send_response(ResultMsg::InvalidMsg);
                }
            },
            DialogInput::Accept => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
                let app_session = self
                    .app_session
                    .take()
                    .expect("there should be some current state to accept");
                let last_op_cat = match app_session.get_undo_name() {
                    Some((cat, _desc)) => cat.clone(),
                    None => collomatique_ops::OpCategory::None,
                };
                sender
                    .output(DialogOutput::NewData(app_session.commit((
                        last_op_cat,
                        format!("Exécution de {}", self.path.to_string_lossy()),
                    ))))
                    .unwrap();
            }
            DialogInput::ProcessFinished => {
                self.worker = None;
            }
            DialogInput::Error(error) => {
                self.end_with_error = true;
                self.error_dialog
                    .sender()
                    .send(error_dialog::DialogInput::Show(error))
                    .unwrap();
            }
            DialogInput::Present => {
                self.move_front = true;
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.adjust_scrolling {
            let adj = widgets.scrolled_window.vadjustment();
            adj.set_value(adj.upper());
        }
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        _sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        self.move_front = false;
        match message {
            DialogCmdOutput::AdjustScrolling => {
                self.adjust_scrolling = true;
            }
        }
    }
}

impl Dialog {
    fn has_modifications(&self) -> bool {
        self.app_session.as_ref().map_or(false, |s| s.can_undo())
    }

    fn send_response(&self, msg: ColloResultMsg) {
        if let Some(worker) = self.worker.as_ref() {
            match worker.send_rpc_message(msg) {
                // The worker already exited: nothing to respond to (also handled by the
                // separate `ProcessFinished` event). Harmless, so ignore it.
                Ok(()) | Err(SendError::Finished) => {}
                Err(SendError::Io(e)) => {
                    eprintln!("Erreur d'envoi de la réponse RPC au sous-processus : {e}");
                }
            }
        }
    }

    fn add_error(&mut self, sender: ComponentSender<Self>, data: String) {
        self.errors.guard().push_back(data);
        sender.oneshot_command(async move {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            DialogCmdOutput::AdjustScrolling
        });
    }
}

fn format_single_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '\'');
    if !needs_quotes {
        return arg.to_string();
    }
    format!("{arg:?}")
}

pub(super) fn format_args_label(args: &[String]) -> String {
    if args.is_empty() {
        return String::new();
    }
    let formatted = args
        .iter()
        .map(|arg| format_single_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    format!("Arguments : {formatted}")
}

#[cfg(test)]
mod tests {
    use super::format_args_label;

    #[test]
    fn empty_args_produce_empty_label() {
        assert_eq!(format_args_label(&[]), "");
    }

    #[test]
    fn simple_args_are_space_separated_without_quotes() {
        let args = vec![
            "--sheet".to_string(),
            "Feuil1".to_string(),
            "/tmp/élèves.csv".to_string(),
        ];
        assert_eq!(
            format_args_label(&args),
            "Arguments : --sheet Feuil1 /tmp/élèves.csv"
        );
    }

    #[test]
    fn args_with_spaces_quotes_or_empty_are_quoted_and_escaped() {
        let args = vec![
            "fichier élèves.csv".to_string(),
            "".to_string(),
            "a\"b\\c".to_string(),
            "l'école.xlsx".to_string(),
        ];
        assert_eq!(
            format_args_label(&args),
            "Arguments : \"fichier élèves.csv\" \"\" \"a\\\"b\\\\c\" \"l'école.xlsx\""
        );
    }

    #[test]
    fn args_with_control_characters_use_escape_sequences() {
        let args = vec![
            "--delimiter".to_string(),
            "\t".to_string(),
            "ligne1\nligne2\r".to_string(),
        ];
        assert_eq!(
            format_args_label(&args),
            "Arguments : --delimiter \"\\t\" \"ligne1\\nligne2\\r\""
        );
    }
}
