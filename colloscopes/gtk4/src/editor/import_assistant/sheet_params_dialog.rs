use gtk::prelude::{BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::prelude::ComponentController;
use relm4::{Component, ComponentParts, ComponentSender, Controller, SimpleComponent};
use relm4::{adw, gtk};
use std::path::PathBuf;

use super::DocumentPayload;
use crate::widgets::sheet_params::{self, SheetReadParams};

/// Modal dialog asking for the reading parameters of a tabular document before
/// choosing an existing import script to run on it.
pub struct Dialog {
    hidden: bool,
    move_front: bool,
    /// The file the parameters apply to, shown in the title and returned on
    /// validation.
    path: Option<PathBuf>,
    /// Whether the parameters currently yield at least one row to import.
    can_validate: bool,
    params: Controller<sheet_params::Widget>,
}

#[derive(Debug)]
pub enum DialogInput {
    Show {
        path: PathBuf,
        payload: DocumentPayload,
    },
    Cancel,
    Accept,

    WidgetValidity(bool),
    WidgetFinished(SheetReadParams),
}

#[derive(Debug)]
pub enum DialogOutput {
    Finished {
        path: PathBuf,
        params: SheetReadParams,
    },
    Cancel,
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl Dialog {
    fn filename(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn generate_title(&self) -> String {
        let filename = self.filename();
        if filename.is_empty() {
            String::from("Paramètres de lecture")
        } else {
            format!("Paramètres de lecture : {filename}")
        }
    }
}

#[relm4::component(pub)]
impl SimpleComponent for Dialog {
    type Init = ();

    type Input = DialogInput;
    type Output = DialogOutput;

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(&model.generate_title()),
            set_default_size: (750, 550),
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::Cancel);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(DialogInput::Cancel);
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
                        set_title: "Paramètres de lecture",
                        #[watch]
                        set_subtitle: &model.filename(),
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Suivant",
                        add_css_class: "suggested-action",
                        #[watch]
                        set_sensitive: model.can_validate,
                        connect_clicked => DialogInput::Accept,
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
                        DialogInput::WidgetValidity(valid)
                    }
                    sheet_params::WidgetOutput::Finished { params, .. } => {
                        DialogInput::WidgetFinished(params)
                    }
                });

        let model = Dialog {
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
            DialogInput::Show { path, payload } => {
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
            DialogInput::Cancel => {
                self.path = None;
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender.output(DialogOutput::Cancel).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden && self.can_validate {
                    self.params.emit(sheet_params::WidgetInput::Finish);
                }
            }
            DialogInput::WidgetValidity(valid) => {
                self.can_validate = valid;
            }
            DialogInput::WidgetFinished(params) => {
                let path = self.path.take();
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    if let Some(path) = path {
                        sender
                            .output(DialogOutput::Finished { path, params })
                            .unwrap();
                    }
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
