//! Modal confirmation dialog shown before deleting a local managed import script.

use gtk::prelude::{BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::{ComponentParts, ComponentSender, RelmWidgetExt, SimpleComponent, gtk};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    script_id: String,
    script_name: String,
}

#[derive(Debug)]
pub enum DialogInput {
    Show { id: String, name: String },
    Confirm,
    Cancel,
}

#[derive(Debug)]
pub enum DialogOutput {
    Confirmed {
        id: String,
        name: String,
    },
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
        dialog = gtk::Window {
            set_modal: true,
            set_resizable: false,
            #[watch]
            set_visible: !model.hidden,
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
            #[wrap(Some)]
            set_titlebar = &gtk::Box {
                set_visible: false,
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 20,
                set_margin_all: 25,

                gtk::Label {
                    set_use_markup: false,
                    set_wrap: true,
                    set_max_width_chars: 45,
                    set_halign: gtk::Align::Center,
                    set_justify: gtk::Justification::Center,
                    set_attributes: Some(
                        &gtk::pango::AttrList::from_string("weight bold, scale 1.2").unwrap(),
                    ),
                    #[watch]
                    set_label: &format!("Supprimer le script « {} » ?", model.script_name),
                },

                gtk::Label {
                    set_label: "Cette action supprime définitivement le script du recueil local.",
                    set_wrap: true,
                    set_halign: gtk::Align::Center,
                    set_justify: gtk::Justification::Center,
                },

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 10,
                    set_halign: gtk::Align::Center,

                    #[name(cancel_button)]
                    gtk::Button {
                        set_size_request: (200, 40),
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },

                    gtk::Button {
                        set_size_request: (200, 40),
                        set_label: "Supprimer",
                        add_css_class: "destructive-action",
                        connect_clicked => DialogInput::Confirm,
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
            script_id: String::new(),
            script_name: String::new(),
        };

        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        match msg {
            DialogInput::Show { id, name } => {
                self.hidden = false;
                self.move_front = true;
                self.script_id = id;
                self.script_name = name;
            }
            DialogInput::Confirm => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender
                        .output(DialogOutput::Confirmed {
                            id: self.script_id.clone(),
                            name: self.script_name.clone(),
                        })
                        .unwrap();
                }
            }
            DialogInput::Cancel => {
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
            widgets.cancel_button.grab_focus();
        }
    }
}
