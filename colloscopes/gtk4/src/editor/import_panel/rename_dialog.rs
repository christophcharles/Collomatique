//! Modal dialog to rename a local managed import script.

use adw::prelude::{EditableExt, EntryRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::{ComponentParts, ComponentSender, SimpleComponent, adw, gtk};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    reset_entry: bool,
    script_id: String,
    name: String,
    error: Option<String>,
}

#[derive(Debug)]
pub enum DialogInput {
    Show { id: String, current_name: String },
    UpdateName(String),
    Accept,
    Cancel,
}

#[derive(Debug)]
pub enum DialogOutput {
    Renamed {
        new_name: String,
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
        root_window = adw::Window {
            set_modal: true,
            set_resizable: false,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Renommer le script"),
            // Reset AdwWindow's built-in 360x200 minimum size so this compact
            // dialog hugs its single row vertically.
            set_size_request: (-1, -1),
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
                        set_title: "Renommer le script",
                    },
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Valider",
                        add_css_class: "suggested-action",
                        #[watch]
                        set_sensitive: !model.name.trim().is_empty(),
                        connect_clicked => DialogInput::Accept,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_valign: gtk::Align::Start,
                    set_width_request: 400,
                    set_margin_top: 16,
                    set_margin_bottom: 20,
                    set_margin_start: 16,
                    set_margin_end: 16,
                    set_spacing: 12,

                    adw::PreferencesGroup {
                        set_hexpand: true,
                        #[name(entry)]
                        adw::EntryRow {
                            set_use_markup: false,
                            set_title: "Nouveau nom du script",
                            #[track(model.reset_entry)]
                            set_text: &model.name,
                            connect_text_notify[sender] => move |widget| {
                                let text: String = widget.text().into();
                                sender.input(DialogInput::UpdateName(text));
                            },
                            connect_entry_activated => DialogInput::Accept,
                        },
                    },

                    gtk::Label {
                        add_css_class: "error",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_wrap: true,
                        #[watch]
                        set_visible: model.error.is_some(),
                        #[watch]
                        set_label: model.error.as_deref().unwrap_or(""),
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
            reset_entry: false,
            script_id: String::new(),
            name: String::new(),
            error: None,
        };

        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        self.reset_entry = false;

        match msg {
            DialogInput::Show { id, current_name } => {
                self.hidden = false;
                self.move_front = true;
                self.reset_entry = true;
                self.script_id = id;
                self.name = current_name;
                self.error = None;
            }
            DialogInput::UpdateName(text) => {
                if self.name != text {
                    self.name = text;
                    self.error = None;
                }
            }
            DialogInput::Accept => {
                if self.hidden {
                    return;
                }
                match collomatique_settings::import_scripts::rename_local(
                    &self.script_id,
                    &self.name,
                ) {
                    Ok(new_name) => {
                        self.hidden = true;
                        self.error = None;
                        sender.output(DialogOutput::PresentParent).unwrap();
                        sender.output(DialogOutput::Renamed { new_name }).unwrap();
                    }
                    Err(err) => {
                        self.error = Some(err);
                    }
                }
            }
            DialogInput::Cancel => {
                if !self.hidden {
                    self.hidden = true;
                    self.error = None;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.reset_entry {
            widgets.entry.grab_focus();
            widgets.entry.select_region(0, -1);
        }
    }
}
