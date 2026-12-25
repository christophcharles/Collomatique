//! Modal read-only dialog displaying the Python source code of an import script.

use gtk::prelude::{AdjustmentExt, ButtonExt, GtkWindowExt, TextBufferExt, TextViewExt, WidgetExt};
use relm4::{Component, ComponentParts, ComponentSender, adw, gtk};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    code_dirty: bool,
    reset_scroll: bool,
    copied_toast: bool,
    title: String,
    subtitle: String,
    code: String,
}

#[derive(Debug)]
pub enum DialogInput {
    Show {
        title: String,
        subtitle: String,
        code: String,
    },
    Copy,
    Close,
}

#[derive(Debug)]
pub enum DialogOutput {
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

#[relm4::component(pub)]
impl Component for Dialog {
    type Init = ();
    type Input = DialogInput;
    type Output = DialogOutput;
    type CommandOutput = ();

    view! {
        #[root]
        root_window = adw::Window {
            set_modal: true,
            set_default_size: (750, 620),
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            #[watch]
            set_title: Some(&model.title),
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::Close);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(DialogInput::Close);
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
                        set_title: &model.title,
                        #[watch]
                        set_subtitle: &model.subtitle,
                    },
                    pack_start = &gtk::Button {
                        set_tooltip_text: Some("Copier le code dans le presse-papiers"),
                        adw::ButtonContent {
                            set_icon_name: "edit-copy-symbolic",
                            set_label: "Copier",
                        },
                        connect_clicked => DialogInput::Copy,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Fermer",
                        connect_clicked => DialogInput::Close,
                    },
                },
                #[wrap(Some)]
                #[name(toast_overlay)]
                set_content = &adw::ToastOverlay {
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
                                #[track(model.code_dirty)]
                                set_text: &model.code,
                            },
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
            code_dirty: false,
            reset_scroll: false,
            copied_toast: false,
            title: String::new(),
            subtitle: String::new(),
            code: String::new(),
        };

        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.move_front = false;
        self.code_dirty = false;
        self.reset_scroll = false;
        self.copied_toast = false;

        match msg {
            DialogInput::Show {
                title,
                subtitle,
                code,
            } => {
                self.hidden = false;
                self.move_front = true;
                self.code_dirty = true;
                self.reset_scroll = true;
                self.title = title;
                self.subtitle = subtitle;
                self.code = code;
            }
            DialogInput::Copy => {
                root.clipboard().set_text(&self.code);
                self.copied_toast = true;
            }
            DialogInput::Close => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.reset_scroll {
            widgets.scrolled_window.vadjustment().set_value(0.0);
            widgets.scrolled_window.hadjustment().set_value(0.0);
        }
        if self.copied_toast {
            widgets.toast_overlay.dismiss_all();
            let toast = adw::Toast::new("Code copié dans le presse-papiers");
            toast.set_timeout(2);
            widgets.toast_overlay.add_toast(toast);
        }
        if self.move_front {
            widgets.toast_overlay.dismiss_all();
            widgets.root_window.present();
        }
    }
}
