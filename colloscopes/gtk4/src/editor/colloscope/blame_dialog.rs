use gtk::prelude::{BoxExt, ButtonExt, GtkWindowExt, OrientableExt, ToggleButtonExt, WidgetExt};
use relm4::typed_view::list::{RelmListItem, TypedListView};
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, RelmWidgetExt,
    SimpleComponent,
};
use relm4::{adw, gtk};

use collomatique_constraints_colloscopes::SeverityLevel;

use crate::widgets::debug_view::{DebugView, DebugViewInput};

/// The debug view is never cleared — successive verifications are separated by
/// injected header lines instead — so it needs a cap: one CBC log per edit adds
/// up over an editing session.
const MAX_DEBUG_LINES: usize = 10_000;

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    /// Whether the debug output replaces the warnings list in the window body.
    show_debug: bool,
    warnings: ComputationState,
    messages: TypedListView<BlameEntry, gtk::SingleSelection>,
    debug_view: Controller<DebugView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComputationState {
    Debouncing,
    ComputingConstraints,
    RecomputingWarnings,
    ResultAvailable(Result<Vec<(SeverityLevel, String)>, String>),
}

impl ComputationState {
    fn as_ref(&self) -> Option<&Result<Vec<(SeverityLevel, String)>, String>> {
        match self {
            ComputationState::ResultAvailable(res) => Some(res),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum DialogInput {
    Show,
    Close,
    Update(ComputationState),
    /// Show (`true`) or hide (`false`) the debug output.
    ToggleDebug(bool),
    /// Append verbatim text to the debug output. The caller supplies the
    /// newlines.
    DebugAppend(String),
}

impl Dialog {
    fn is_debouncing(&self) -> bool {
        matches!(&self.warnings, ComputationState::Debouncing)
    }

    fn is_constructing_constraints(&self) -> bool {
        matches!(&self.warnings, ComputationState::ComputingConstraints)
    }

    fn is_rebuilding_warnings(&self) -> bool {
        matches!(&self.warnings, ComputationState::RecomputingWarnings)
    }

    fn has_warnings(&self) -> bool {
        matches!(
            &self.warnings,
            ComputationState::ResultAvailable(Ok(w)) if !w.is_empty()
        )
    }
}

#[derive(Debug)]
pub enum DialogOutput {
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own. This
    /// window is not modal, but closing it hands the foreground away all the
    /// same.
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
            set_resizable: true,
            #[watch]
            set_visible: !model.hidden,
            set_title: Some("Vérification du colloscope"),
            set_default_size: (560, 440),
            set_size_request: (440, 340),

            adw::ToolbarView {
                add_top_bar = &adw::HeaderBar {
                    set_show_start_title_buttons: false,
                    set_show_end_title_buttons: false,
                    #[wrap(Some)]
                    set_title_widget = &adw::WindowTitle {
                        set_title: "Vérification du colloscope",
                    },
                    #[name(terminal_toggle)]
                    pack_start = &gtk::ToggleButton {
                        set_icon_name: "utilities-terminal-symbolic",
                        // Block the `toggled` handler while we set `active` programmatically:
                        // otherwise the setter re-emits `toggled`, which re-sends `ToggleDebug`,
                        // which sets `active` again — an infinite loop under rapid clicking.
                        // `#[track]` keeps the setter (and its update) from running for nothing.
                        #[track(terminal_toggle.is_active() != model.show_debug)]
                        #[block_signal(toggled_handler)]
                        set_active: model.show_debug,
                        set_tooltip: "Afficher/Cacher la sortie de débogage",
                        connect_toggled[sender] => move |btn| {
                            sender.input(DialogInput::ToggleDebug(btn.is_active()));
                        } @toggled_handler,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Fermer",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Close,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_vexpand: true,
                    gtk::Box {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_margin_top: 16,
                        set_margin_bottom: 20,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        #[watch]
                        set_visible: model.show_debug,
                        append: model.debug_view.widget(),
                    },
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                        #[watch]
                        set_visible: !model.show_debug && !model.has_warnings(),
                        gtk::Box {
                            set_orientation: gtk::Orientation::Vertical,
                            set_hexpand: true,
                            set_vexpand: true,
                            set_margin_top: 16,
                            set_margin_bottom: 20,
                            set_margin_start: 16,
                            set_margin_end: 16,
                            gtk::Box {
                                set_hexpand: true,
                                set_vexpand: true,
                                set_halign: gtk::Align::Center,
                                set_valign: gtk::Align::Center,
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 10,
                                #[watch]
                                set_visible: model.is_debouncing(),
                                adw::Spinner {
                                    set_size_request: (24, 24),
                                },
                                gtk::Label {
                                    add_css_class: "heading",
                                    set_label: "En attente des données…",
                                },
                            },
                            gtk::Box {
                                set_hexpand: true,
                                set_vexpand: true,
                                set_halign: gtk::Align::Center,
                                set_valign: gtk::Align::Center,
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 10,
                                #[watch]
                                set_visible: model.is_constructing_constraints(),
                                adw::Spinner {
                                    set_size_request: (24, 24),
                                },
                                gtk::Label {
                                    add_css_class: "heading",
                                    set_label: "Contraintes en cours de construction…",
                                },
                            },
                            gtk::Box {
                                set_hexpand: true,
                                set_vexpand: true,
                                set_halign: gtk::Align::Center,
                                set_valign: gtk::Align::Center,
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 10,
                                #[watch]
                                set_visible: model.is_rebuilding_warnings(),
                                adw::Spinner {
                                    set_size_request: (24, 24),
                                },
                                gtk::Label {
                                    add_css_class: "heading",
                                    set_label: "Vérification du colloscope en cours…",
                                },
                            },
                            gtk::Box {
                                set_hexpand: true,
                                set_vexpand: true,
                                set_halign: gtk::Align::Center,
                                set_valign: gtk::Align::Center,
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 10,
                                add_css_class: "success",
                                #[watch]
                                set_visible: matches!(&model.warnings, ComputationState::ResultAvailable(Ok(w)) if w.is_empty()),
                                gtk::Image {
                                    set_pixel_size: 24,
                                    set_icon_name: Some("object-select-symbolic"),
                                },
                                gtk::Label {
                                    add_css_class: "heading",
                                    set_label: "Toutes les contraintes sont satisfaites",
                                },
                            },
                            gtk::Box {
                                set_hexpand: true,
                                set_vexpand: true,
                                set_halign: gtk::Align::Center,
                                set_valign: gtk::Align::Center,
                                set_orientation: gtk::Orientation::Horizontal,
                                set_spacing: 10,
                                add_css_class: "error",
                                #[watch]
                                set_visible: matches!(&model.warnings, ComputationState::ResultAvailable(Err(_))),
                                gtk::Image {
                                    set_pixel_size: 24,
                                    set_icon_name: Some("dialog-error-symbolic"),
                                },
                                gtk::Label {
                                    add_css_class: "heading",
                                    set_use_markup: false,
                                    set_wrap: true,
                                    #[watch]
                                    set_label: &model.warnings.as_ref()
                                        .and_then(|r| r.as_ref().err())
                                        .map(|e| e.to_string())
                                        .unwrap_or_default(),
                                },
                            },
                        },
                    },
                    gtk::ScrolledWindow {
                        set_hexpand: true,
                        set_vexpand: true,
                        set_margin_top: 16,
                        set_margin_bottom: 20,
                        set_margin_start: 16,
                        set_margin_end: 16,
                        set_policy: (gtk::PolicyType::Never, gtk::PolicyType::Automatic),
                        #[watch]
                        set_visible: !model.show_debug && model.has_warnings(),
                        #[local_ref]
                        messages_listview -> gtk::ListView {
                            set_hexpand: true,
                            set_vexpand: true,
                            add_css_class: "boxed-list",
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
        let messages: TypedListView<BlameEntry, gtk::SingleSelection> = TypedListView::new();

        let debug_view = DebugView::builder().launch(Some(MAX_DEBUG_LINES)).detach();

        let model = Dialog {
            hidden: true,
            move_front: false,
            show_debug: false,
            warnings: ComputationState::ComputingConstraints,
            messages,
            debug_view,
        };

        let messages_listview = &model.messages.view;

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.move_front = false;
        match msg {
            DialogInput::Show => {
                self.hidden = false;
                self.move_front = true;
            }
            DialogInput::Close => {
                if !self.hidden {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                }
            }
            DialogInput::Update(warnings) => {
                self.warnings = warnings;
                self.update_messages();
            }
            DialogInput::ToggleDebug(show) => {
                self.show_debug = show;
            }
            DialogInput::DebugAppend(text) => {
                // The debug view keeps accumulating even while the dialog is
                // hidden: it is a log of the whole session, not of one opening.
                self.debug_view.emit(DebugViewInput::Append(text));
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
    }
}

impl Dialog {
    fn update_messages(&mut self) {
        self.messages.clear();
        if let ComputationState::ResultAvailable(Ok(warnings)) = &self.warnings {
            self.messages
                .extend_from_iter(warnings.iter().map(|(s, m)| BlameEntry {
                    severity: *s,
                    message: m.clone(),
                }));
        }
    }
}

struct BlameEntry {
    severity: SeverityLevel,
    message: String,
}

struct BlameEntryWidgets {
    icon: gtk::Image,
    label: gtk::Label,
}

impl BlameEntry {
    fn icon_name(&self) -> &'static str {
        match self.severity {
            SeverityLevel::Infeasibility => "computer-fail-symbolic",
            SeverityLevel::Structural | SeverityLevel::Quality => "dialog-error-symbolic",
            SeverityLevel::Progressive => "dialog-warning-symbolic",
            SeverityLevel::Preference => "dialog-information-symbolic",
        }
    }

    fn css_class(&self) -> &'static str {
        match self.severity {
            SeverityLevel::Infeasibility | SeverityLevel::Structural | SeverityLevel::Quality => {
                "error"
            }
            SeverityLevel::Progressive | SeverityLevel::Preference => "warning",
        }
    }
}

impl RelmListItem for BlameEntry {
    type Root = gtk::Box;
    type Widgets = BlameEntryWidgets;

    fn setup(_list_item: &gtk::ListItem) -> (Self::Root, Self::Widgets) {
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .margin_start(12)
            .margin_end(12)
            .margin_top(10)
            .margin_bottom(10)
            .build();

        let icon = gtk::Image::builder().valign(gtk::Align::Center).build();
        let label = gtk::Label::builder()
            .halign(gtk::Align::Start)
            .xalign(0.0)
            .wrap(true)
            .use_markup(false)
            .hexpand(true)
            .build();

        root.append(&icon);
        root.append(&label);

        (root, BlameEntryWidgets { icon, label })
    }

    fn bind(&mut self, widgets: &mut Self::Widgets, root: &mut Self::Root) {
        root.remove_css_class("error");
        root.remove_css_class("warning");
        root.add_css_class(self.css_class());
        widgets.icon.set_icon_name(Some(self.icon_name()));
        widgets.label.set_label(&self.message);
    }
}
