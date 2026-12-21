//! Confirmation dialog shown before discarding a non-empty Import Assistant plan.

use gtk::prelude::{BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::gtk;
use relm4::{ComponentParts, ComponentSender, RelmWidgetExt, SimpleComponent};

pub struct CancelDialog {
    hidden: bool,
    move_front: bool,
}

#[derive(Debug)]
pub enum CancelDialogInput {
    Show,
    ConfirmCancel,
    KeepEditing,
}

#[derive(Debug)]
pub enum CancelDialogOutput {
    ConfirmCancel,
    KeepEditing,
}

#[relm4::component(pub)]
impl SimpleComponent for CancelDialog {
    type Init = ();

    type Input = CancelDialogInput;
    type Output = CancelDialogOutput;

    view! {
        dialog = gtk::Window {
            set_modal: true,
            set_resizable: false,
            #[watch]
            set_visible: !model.hidden,
            connect_close_request[sender] => move |_| {
                sender.input(CancelDialogInput::KeepEditing);
                gtk::glib::Propagation::Stop
            },
            add_controller = gtk::EventControllerKey {
                connect_key_pressed[sender] => move |_, key, _, _| {
                    if key == gtk::gdk::Key::Escape {
                        sender.input(CancelDialogInput::KeepEditing);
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
                    set_label: "Abandonner l'importation en cours ?",
                    set_halign: gtk::Align::Center,
                },

                gtk::Label {
                    set_label: "Les étapes configurées dans l'assistant seront perdues.",
                    set_wrap: true,
                    set_halign: gtk::Align::Center,
                    set_justify: gtk::Justification::Center,
                },

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 10,
                    set_halign: gtk::Align::Center,

                    #[name(keep_editing_button)]
                    gtk::Button {
                        set_size_request: (200, 40),
                        set_label: "Continuer l'édition",
                        connect_clicked[sender] => move |_| {
                            sender.input(CancelDialogInput::KeepEditing);
                        },
                    },

                    gtk::Button {
                        set_size_request: (200, 40),
                        set_label: "Abandonner",
                        add_css_class: "destructive-action",
                        connect_clicked[sender] => move |_| {
                            sender.input(CancelDialogInput::ConfirmCancel);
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
        let model = CancelDialog {
            hidden: true,
            move_front: false,
        };
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        match msg {
            CancelDialogInput::Show => {
                self.hidden = false;
                self.move_front = true;
            }
            CancelDialogInput::ConfirmCancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(CancelDialogOutput::ConfirmCancel).unwrap();
                }
            }
            CancelDialogInput::KeepEditing => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(CancelDialogOutput::KeepEditing).unwrap();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.dialog.present();
            widgets.keep_editing_button.grab_focus();
        }
    }
}
