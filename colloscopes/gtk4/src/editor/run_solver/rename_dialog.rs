use gtk::prelude::{
    BoxExt, ButtonExt, EntryBufferExt, EntryBufferExtManual, EntryExt, GtkWindowExt, WidgetExt,
};
use relm4::gtk::prelude::OrientableExt;
use relm4::{ComponentParts, ComponentSender, RelmWidgetExt, SimpleComponent};
use relm4::{adw, gtk};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    should_redraw: bool,
    entry: String,
}

#[derive(Debug)]
pub enum DialogInput {
    /// Open on the window's current name.
    Show(String),
    Cancel,
    Accept,
    UpdateEntry(String),
}

#[derive(Debug)]
pub enum DialogOutput {
    /// The new name, verbatim: the caller decides what an empty one means.
    Accepted(String),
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
            set_resizable: false,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Renommer la fenêtre"),
            set_size_request: (-1, -1),
            connect_close_request[sender] => move |_| {
                sender.input(DialogInput::Cancel);
                gtk::glib::Propagation::Stop
            },

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Accept,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_hexpand: true,
                    set_margin_all: 10,
                    set_spacing: 15,
                    set_orientation: gtk::Orientation::Vertical,
                    gtk::Label {
                        set_hexpand: true,
                        set_halign: gtk::Align::Start,
                        set_label: "Nom de cette fenêtre de résolution\n\
                                    (laisser vide pour revenir au nom par défaut)",
                    },
                    #[name(entry)]
                    gtk::Entry {
                        set_placeholder_text: Some("Nom de la fenêtre"),
                        set_buffer = &gtk::EntryBuffer {
                            #[track(model.should_redraw)]
                            set_text: &model.entry,
                            connect_text_notify[sender] => move |widget| {
                                let text: String = widget.text().into();
                                sender.input(DialogInput::UpdateEntry(text));
                            },
                        },
                        connect_activate[sender] => move |_widget| {
                            sender.input(DialogInput::Accept);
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
            should_redraw: false,
            entry: String::new(),
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.should_redraw = false;
        self.move_front = false;
        match msg {
            DialogInput::Show(text) => {
                self.hidden = false;
                self.move_front = true;
                self.should_redraw = true;
                self.entry = text;
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Accept => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender
                        .output(DialogOutput::Accepted(self.entry.clone()))
                        .unwrap();
                }
            }
            DialogInput::UpdateEntry(entry) => {
                self.entry = entry;
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.should_redraw {
            widgets.entry.grab_focus();
        }
    }
}
