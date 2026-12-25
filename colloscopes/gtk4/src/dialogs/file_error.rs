use gtk::prelude::{BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::gtk;
use relm4::{ComponentParts, ComponentSender, RelmWidgetExt, SimpleComponent};
use std::path::PathBuf;

#[derive(Debug)]
pub enum Type {
    Open,
    Save,
}

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    err_type: Type,
    path: PathBuf,
    err_info: String,
}

#[derive(Debug)]
pub enum DialogInput {
    Show(Type, PathBuf, String),
    Hide,
}

impl Dialog {
    fn generate_secondary_text(&self) -> String {
        format!(
            "Erreur à l'{} du fichier {}\n\n{}",
            match self.err_type {
                Type::Open => "ouverture",
                Type::Save => "enregistrement",
            },
            self.path.display(),
            self.err_info
        )
    }
}

#[derive(Debug)]
pub enum DialogOutput {
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[relm4::component(pub)]
impl SimpleComponent for Dialog {
    type Init = ();

    type Input = DialogInput;
    type Output = DialogOutput;

    view! {
        dialog = gtk::Window {
            set_modal: true,
            set_resizable: false,
            #[watch]
            set_visible: !model.hidden,
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::Hide);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(DialogInput::Hide);
                        gtk::glib::Propagation::Stop
                    } else {
                        gtk::glib::Propagation::Proceed
                    }
                }
            },
            #[wrap(Some)]
            set_titlebar = &gtk::Box {
                set_visible: false,
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 20,
                set_margin_all: 25,

                gtk::Label {
                    add_css_class: "title-2",
                    set_label: "Erreur !",
                    set_halign: gtk::Align::Center,
                },

                gtk::ScrolledWindow {
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    set_propagate_natural_height: true,
                    set_max_content_height: 400,

                    gtk::Label {
                        #[watch]
                        set_label: &model.generate_secondary_text(),
                        set_use_markup: false,
                        set_wrap: true,
                        set_wrap_mode: gtk::pango::WrapMode::WordChar,
                        set_max_width_chars: 60,
                        set_selectable: true,
                        set_halign: gtk::Align::Center,
                        set_justify: gtk::Justification::Center,
                    },
                },

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_halign: gtk::Align::Center,

                    gtk::Button {
                        set_size_request: (200, 40),
                        set_label: "Ok",
                        connect_clicked[sender] => move |_| {
                            sender.input(DialogInput::Hide);
                        },
                    },
                },
            },
        }
    }

    fn init(
        _params: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = Dialog {
            hidden: true,
            move_front: false,
            err_type: Type::Open,
            path: PathBuf::new(),
            err_info: String::new(),
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        match msg {
            DialogInput::Show(err_type, path, err_info) => {
                self.path = path;
                self.err_type = err_type;
                self.err_info = err_info;
                self.hidden = false;
                self.move_front = true;
            }
            DialogInput::Hide => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.dialog.present();
        }
    }
}
