use gtk::prelude::{BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::prelude::ComponentController;
use relm4::{Component, ComponentParts, ComponentSender, Controller, SimpleComponent};
use relm4::{adw, gtk};
use std::path::PathBuf;

use collomatique_sheets::Sheet;

use super::DocumentPayload;
use crate::widgets::sheet_params::{self, SheetReadParams};

/// The import assistant, for now reduced to the parameters a document is read
/// with.
///
/// Modal: the document being imported into must not move under the assistant.
pub struct Window {
    hidden: bool,
    move_front: bool,
    /// The file the parameters apply to, only for the window title.
    path: Option<PathBuf>,
    /// Whether the parameters currently produce a readable document.
    can_validate: bool,
    params: Controller<sheet_params::Widget>,
}

#[derive(Debug)]
pub enum WindowInput {
    Show {
        path: PathBuf,
        payload: DocumentPayload,
    },
    Cancel,
    Accept,

    WidgetValidity(bool),
    WidgetFinished {
        sheet: Sheet,
        params: SheetReadParams,
    },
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
            set_default_size: (750, 550),
            connect_close_request[sender] => move |_| {
                sender.input(WindowInput::Cancel);
                gtk::glib::Propagation::Stop
            },

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => WindowInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        #[watch]
                        set_sensitive: model.can_validate,
                        connect_clicked => WindowInput::Accept,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,

                    append = model.params.widget(),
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
                        WindowInput::WidgetValidity(valid)
                    }
                    sheet_params::WidgetOutput::Finished { sheet, params } => {
                        WindowInput::WidgetFinished { sheet, params }
                    }
                });

        let model = Window {
            hidden: true,
            move_front: false,
            path: None,
            can_validate: false,
            params,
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
                // Whether the fresh document reads is the widget's answer to
                // give, and it comes back as `WidgetValidity`.
                self.can_validate = false;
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
                if !self.hidden {
                    self.hidden = true;
                    sender.output(WindowOutput::PresentParent).unwrap();
                }
            }
            // The rows come back as `WidgetFinished`, which is where the window
            // closes.
            WindowInput::Accept => {
                if !self.hidden && self.can_validate {
                    self.params.emit(sheet_params::WidgetInput::Finish);
                }
            }
            WindowInput::WidgetValidity(valid) => {
                self.can_validate = valid;
            }
            WindowInput::WidgetFinished { sheet, params } => {
                if let Some(path) = self.path.take() {
                    println!("Document importé : {}", path.display());
                    println!("Paramètres : {params:?}");
                }
                println!("{sheet:#?}");

                if !self.hidden {
                    self.hidden = true;
                    sender.output(WindowOutput::PresentParent).unwrap();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
    }
}
