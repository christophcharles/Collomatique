use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, GtkWindowExt, OrientableExt, TextBufferExt, TextViewExt,
    WidgetExt,
};
use relm4::{ComponentParts, ComponentSender, SimpleComponent};
use relm4::{adw, gtk};

use std::path::PathBuf;

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    path: PathBuf,
    text: String,
    args: Vec<String>,
}

#[derive(Debug)]
pub enum DialogInput {
    Show {
        path: PathBuf,
        text: String,
        args: Vec<String>,
    },
    Cancel,
    Run,
}

#[derive(Debug)]
pub enum DialogOutput {
    Run {
        path: PathBuf,
        text: String,
        args: Vec<String>,
    },
    Cancel,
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
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_default_size: (700, 700),
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Exécuter un script Python"),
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
                        set_title: "Exécuter un script Python",
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Exécuter",
                        add_css_class: "destructive-action",
                        connect_clicked => DialogInput::Run,
                    },
                },
                add_top_bar = &adw::Banner {
                    set_title: "N'exécutez pas de scripts d'origine inconnue !",
                    set_revealed: true,
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,
                    #[name(scrolled_window)]
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),
                        gtk::TextView {
                            set_editable: false,
                            set_monospace: true,
                            set_top_margin: 10,
                            set_bottom_margin: 10,
                            set_left_margin: 10,
                            set_right_margin: 10,
                            #[wrap(Some)]
                            set_buffer = &gtk::TextBuffer {
                                #[watch]
                                set_text: &model.text,
                            },
                        }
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
                            set_label: &super::run_python_script::format_args_label(&model.args),
                        },
                    },
                },
            }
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
            path: PathBuf::new(),
            text: String::new(),
            args: Vec::new(),
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        match msg {
            DialogInput::Show { path, text, args } => {
                self.hidden = false;
                self.move_front = true;
                self.path = path;
                self.text = text;
                self.args = args;
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender.output(DialogOutput::Cancel).unwrap();
                }
            }
            DialogInput::Run => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender
                        .output(DialogOutput::Run {
                            path: self.path.clone(),
                            text: self.text.clone(),
                            args: self.args.clone(),
                        })
                        .unwrap();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.scrolled_window.vadjustment().set_value(0.0);
            widgets.scrolled_window.hadjustment().set_value(0.0);
            widgets.root_window.present();
        }
    }
}
