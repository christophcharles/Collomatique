use gtk::prelude::{BoxExt, OrientableExt, WidgetExt};
use relm4::RelmWidgetExt;
use relm4::{Component, ComponentParts, ComponentSender, WorkerController};
use relm4::{adw, gtk};
use std::collections::BTreeSet;
use std::path::PathBuf;

mod file_loader;

#[derive(Debug)]
pub enum LoadingInput {
    Load(PathBuf),
    StopLoading,
}

#[derive(Debug)]
pub enum LoadingOutput {
    Loaded(
        PathBuf,
        collomatique_state_colloscopes::Data,
        BTreeSet<collomatique_storage::Caveat>,
    ),
    Failed(PathBuf, String),
}

#[derive(Debug)]
pub enum LoadingCmdOutput {
    Loaded(
        PathBuf,
        collomatique_state_colloscopes::Data,
        BTreeSet<collomatique_storage::Caveat>,
    ),
    Failed(PathBuf, String),
}

pub struct LoadingPanel {
    path: Option<PathBuf>,
    worker: Option<WorkerController<file_loader::FileLoader>>,
}

impl LoadingPanel {
    fn generate_loading_title(&self) -> String {
        match &self.path {
            Some(path) => match path.file_name() {
                Some(name) => format!("Chargement de {}…", name.to_string_lossy()),
                None => "Chargement du colloscope…".into(),
            },
            None => String::new(),
        }
    }

    fn generate_loading_subtitle(&self) -> String {
        match &self.path {
            Some(path) => match path.parent() {
                Some(dir) => dir.to_string_lossy().to_string(),
                None => String::new(),
            },
            None => String::new(),
        }
    }

    fn generate_loading_tooltip(&self) -> Option<String> {
        self.path
            .as_ref()
            .map(|path| path.to_string_lossy().to_string())
    }
}

#[relm4::component(pub)]
impl Component for LoadingPanel {
    type Input = LoadingInput;
    type Output = LoadingOutput;
    type Init = super::recent_menu::RecentMenu;
    type CommandOutput = LoadingCmdOutput;

    view! {
        #[root]
        adw::ToolbarView {
            add_top_bar = &adw::HeaderBar {
                #[name(menu_button)]
                pack_end = &gtk::MenuButton {
                    set_icon_name: "open-menu-symbolic",
                    set_tooltip_text: Some("Menu principal"),
                    set_menu_model: Some(&main_menu),
                },
                pack_end = &gtk::Image {
                    set_icon_name: Some("dialog-warning-symbolic"),
                    set_tooltip: &super::in_dev_tooltip(),
                    set_visible: super::in_dev_shown(),
                },
            },
            #[wrap(Some)]
            set_content = &adw::Clamp {
                set_maximum_size: 520,
                set_tightening_threshold: 400,
                set_hexpand: true,
                set_vexpand: true,
                set_valign: gtk::Align::Center,

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_margin_top: 24,
                    set_margin_bottom: 24,
                    set_margin_start: 24,
                    set_margin_end: 24,
                    set_spacing: 14,
                    set_hexpand: true,
                    set_valign: gtk::Align::Center,

                    adw::Spinner {
                        set_halign: gtk::Align::Center,
                        set_valign: gtk::Align::Center,
                        set_size_request: (48, 48),
                    },
                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 4,
                        set_hexpand: true,
                        #[watch]
                        set_tooltip_text: model.generate_loading_tooltip().as_deref(),

                        gtk::Label {
                            add_css_class: "title-3",
                            set_use_markup: false,
                            set_hexpand: true,
                            set_xalign: 0.5,
                            set_ellipsize: gtk::pango::EllipsizeMode::Middle,
                            #[watch]
                            set_label: &model.generate_loading_title(),
                        },
                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            set_use_markup: false,
                            set_hexpand: true,
                            set_xalign: 0.5,
                            set_ellipsize: gtk::pango::EllipsizeMode::Middle,
                            #[watch]
                            set_visible: !model.generate_loading_subtitle().is_empty(),
                            #[watch]
                            set_label: &model.generate_loading_subtitle(),
                        },
                    },
                },
            },
        },
    }

    menu! {
        main_menu: {
            section! {
                "Fermer" => super::CloseAction
            },
            section! {
                "À propos" => super::AboutAction
            }
        }
    }

    fn init(
        recent_menu: Self::Init,
        root: Self::Root,
        _sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = LoadingPanel {
            path: None,
            worker: None,
        };
        let widgets = view_output!();
        recent_menu.attach_to_menu_button(&widgets.menu_button);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            LoadingInput::Load(path) => {
                if Some(&path) == self.path.as_ref() {
                    return;
                }
                self.path = Some(path.clone());
                let worker = file_loader::FileLoader::builder()
                    .detach_worker(())
                    .forward(sender.command_sender(), |x| match x {
                        file_loader::FileLoadingOutput::Failed(path, error) => {
                            LoadingCmdOutput::Failed(path, error)
                        }
                        file_loader::FileLoadingOutput::Loaded(path, data, caveats) => {
                            LoadingCmdOutput::Loaded(path, data, caveats)
                        }
                    });
                worker
                    .sender()
                    .send(file_loader::FileLoadingInput::Load(path))
                    .unwrap();
                self.worker = Some(worker);
            }
            LoadingInput::StopLoading => {
                self.path = None;
                self.worker = None;
            }
        }
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match message {
            LoadingCmdOutput::Loaded(path, data, caveats) => {
                if Some(&path) != self.path.as_ref() {
                    return;
                }
                self.path = None;
                self.worker = None;
                sender
                    .output(LoadingOutput::Loaded(path, data, caveats))
                    .unwrap();
            }
            LoadingCmdOutput::Failed(path, error) => {
                if Some(&path) != self.path.as_ref() {
                    return;
                }
                self.path = None;
                self.worker = None;
                sender.output(LoadingOutput::Failed(path, error)).unwrap();
            }
        }
    }
}
