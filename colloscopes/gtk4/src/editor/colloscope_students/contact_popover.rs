use std::cell::Cell;
use std::rc::Rc;

use gtk::pango;
use gtk::prelude::{
    BoxExt, ButtonExt, EditableExt, EntryExt, EventControllerExt, OrientableExt, PopoverExt,
    WidgetExt,
};
use relm4::gtk;
use relm4::{Component, ComponentParts, ComponentSender};

use collomatique_state_colloscopes::StudentId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactField {
    Email,
    Tel,
}

impl ContactField {
    fn label(self) -> &'static str {
        match self {
            Self::Email => "E-mail",
            Self::Tel => "Téléphone",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Email => "Adresse e-mail",
            Self::Tel => "Numéro de téléphone",
        }
    }

    fn input_purpose(self) -> gtk::InputPurpose {
        match self {
            Self::Email => gtk::InputPurpose::Email,
            Self::Tel => gtk::InputPurpose::Phone,
        }
    }

    fn save_tooltip(self, dirty: bool) -> &'static str {
        match (self, dirty) {
            (Self::Email, true) => "Enregistrer l'e-mail",
            (Self::Email, false) => "Modifiez l'e-mail pour l'enregistrer",
            (Self::Tel, true) => "Enregistrer le téléphone",
            (Self::Tel, false) => "Modifiez le téléphone pour l'enregistrer",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContactPopoverOpenData {
    pub student_id: StudentId,
    pub field: ContactField,
    pub student_name: String,
    pub current_value: Option<String>,
    pub pointing_to: gtk::gdk::Rectangle,
}

#[derive(Debug, Clone)]
pub struct ContactPopoverSyncData {
    pub student_name: String,
    pub current_value: Option<String>,
}

#[derive(Debug)]
pub enum PopoverInput {
    Open(ContactPopoverOpenData),
    Sync(ContactPopoverSyncData),
    Close,
    Closed,
    EntryChanged(String),
    Submit,
    Cancel,
}

#[derive(Debug)]
pub enum PopoverOutput {
    Save(StudentId, ContactField, Option<String>),
    Closed,
}

pub struct Popover {
    open_target: Option<(StudentId, ContactField)>,
    field: ContactField,
    student_name: String,
    initial_value: Option<String>,
    current_text: String,
    dirty: bool,

    sync_entry_text: bool,
    pending_popup: Option<gtk::gdk::Rectangle>,
    pending_popdown: bool,
    suppress_closed: Rc<Cell<bool>>,
    suppress_entry: Rc<Cell<bool>>,
}

impl Popover {
    fn normalized_draft(&self) -> Option<String> {
        let trimmed = self.current_text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }

    fn is_value_dirty(&self) -> bool {
        self.normalized_draft() != self.initial_value
    }
}

#[relm4::component(pub)]
impl Component for Popover {
    type Init = ();
    type Input = PopoverInput;
    type Output = PopoverOutput;
    type CommandOutput = ();

    view! {
        #[root]
        root_popover = gtk::Popover {
            set_autohide: false,
            set_has_arrow: true,
            set_width_request: 280,

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,
                set_spacing: 8,
                set_margin_top: 10,
                set_margin_bottom: 10,
                set_margin_start: 12,
                set_margin_end: 12,

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 2,

                    gtk::Label {
                        add_css_class: "heading",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        set_ellipsize: pango::EllipsizeMode::End,
                        set_max_width_chars: 28,
                        #[watch]
                        set_label: &model.student_name,
                        #[watch]
                        set_tooltip_text: Some(&model.student_name),
                    },

                    gtk::Label {
                        add_css_class: "dimmed",
                        add_css_class: "caption",
                        set_use_markup: false,
                        set_halign: gtk::Align::Start,
                        set_xalign: 0.0,
                        #[watch]
                        set_label: model.field.label(),
                    },
                },

                gtk::Separator {
                    set_orientation: gtk::Orientation::Horizontal,
                },

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    add_css_class: "linked",
                    set_hexpand: true,

                    #[name(entry)]
                    gtk::Entry {
                        set_hexpand: true,
                        #[watch]
                        set_placeholder_text: Some(model.field.placeholder()),
                        #[watch]
                        set_input_purpose: model.field.input_purpose(),
                        connect_activate => PopoverInput::Submit,
                    },

                    gtk::Button {
                        set_icon_name: "object-select-symbolic",
                        #[watch]
                        set_sensitive: model.is_value_dirty(),
                        #[watch]
                        set_tooltip_text: Some(model.field.save_tooltip(model.is_value_dirty())),
                        connect_clicked => PopoverInput::Submit,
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
        let suppress_closed = Rc::new(Cell::new(false));
        let suppress_entry = Rc::new(Cell::new(false));

        {
            let input_sender = sender.input_sender().clone();
            let suppress = Rc::clone(&suppress_closed);
            root.connect_closed(move |_| {
                if !suppress.get() {
                    input_sender.emit(PopoverInput::Closed);
                }
            });
        }

        // Capture Escape at popover level so pressing Escape inside the Entry closes cleanly.
        let key_controller = gtk::EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let input_sender = sender.input_sender().clone();
            key_controller.connect_key_pressed(move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    input_sender.emit(PopoverInput::Cancel);
                    gtk::glib::Propagation::Stop
                } else {
                    gtk::glib::Propagation::Proceed
                }
            });
        }
        root.add_controller(key_controller);

        let model = Self {
            open_target: None,
            field: ContactField::Email,
            student_name: String::new(),
            initial_value: None,
            current_text: String::new(),
            dirty: false,
            sync_entry_text: false,
            pending_popup: None,
            pending_popdown: false,
            suppress_closed,
            suppress_entry: Rc::clone(&suppress_entry),
        };

        let widgets = view_output!();

        {
            let input_sender = sender.input_sender().clone();
            widgets.entry.connect_changed(move |entry| {
                if !suppress_entry.get() {
                    input_sender.emit(PopoverInput::EntryChanged(entry.text().to_string()));
                }
            });
        }

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        self.sync_entry_text = false;
        self.pending_popup = None;
        self.pending_popdown = false;

        match msg {
            PopoverInput::Open(data) => {
                self.open_target = Some((data.student_id, data.field));
                self.field = data.field;
                self.student_name = data.student_name;
                self.initial_value = data.current_value.clone();
                self.current_text = data.current_value.unwrap_or_default();
                self.dirty = false;
                self.sync_entry_text = true;
                self.pending_popup = Some(data.pointing_to);
            }
            PopoverInput::Sync(data) => {
                if self.open_target.is_none() {
                    return;
                }
                self.student_name = data.student_name;
                self.initial_value = data.current_value.clone();
                if !self.dirty {
                    let next_text = data.current_value.unwrap_or_default();
                    if self.current_text != next_text {
                        self.current_text = next_text;
                        self.sync_entry_text = true;
                    }
                }
            }
            PopoverInput::Close => {
                if self.open_target.take().is_some() {
                    self.dirty = false;
                    self.pending_popdown = true;
                }
            }
            PopoverInput::Closed => {
                if !root.is_visible() && self.open_target.take().is_some() {
                    self.dirty = false;
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
            PopoverInput::EntryChanged(text) => {
                self.current_text = text;
                self.dirty = true;
            }
            PopoverInput::Submit => {
                let Some((student_id, field)) = self.open_target.take() else {
                    return;
                };
                let new_value = self.normalized_draft();
                let changed = new_value != self.initial_value;
                self.dirty = false;
                self.suppress_closed.set(true);
                root.popdown();
                self.suppress_closed.set(false);
                sender.output(PopoverOutput::Closed).unwrap();
                if changed {
                    sender
                        .output(PopoverOutput::Save(student_id, field, new_value))
                        .unwrap();
                }
            }
            PopoverInput::Cancel => {
                if self.open_target.take().is_some() {
                    self.dirty = false;
                    self.suppress_closed.set(true);
                    root.popdown();
                    self.suppress_closed.set(false);
                    sender.output(PopoverOutput::Closed).unwrap();
                }
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.sync_entry_text {
            self.suppress_entry.set(true);
            widgets.entry.set_text(&self.current_text);
            self.suppress_entry.set(false);
        }
        if let Some(rect) = self.pending_popup {
            widgets.root_popover.set_pointing_to(Some(&rect));
            widgets.root_popover.popup();
            widgets.entry.grab_focus();
            widgets.entry.select_region(0, -1);
        } else if self.pending_popdown {
            self.suppress_closed.set(true);
            widgets.root_popover.popdown();
            self.suppress_closed.set(false);
        }
    }
}
