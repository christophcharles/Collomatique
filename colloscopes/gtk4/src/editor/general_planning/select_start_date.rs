use chrono::Datelike;
use gtk::prelude::{BoxExt, ButtonExt, GtkWindowExt, WidgetExt};
use libadwaita::glib::TimeZone;
use relm4::gtk::prelude::OrientableExt;
use relm4::{ComponentParts, ComponentSender, RelmWidgetExt, SimpleComponent};
use relm4::{adw, gtk};

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    has_initial_date: bool,
    start_date: collomatique_time::WeekStart,
    current_selected_date: chrono::NaiveDate,
    update_date: bool,
}

#[derive(Debug)]
pub enum DialogInput {
    Show(Option<collomatique_time::WeekStart>),
    Cancel,
    Accept,
    Clear,
    Select(chrono::NaiveDate),
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted(Option<collomatique_time::WeekStart>),
    /// The dialog just closed: whoever owns the window underneath should bring
    /// it back to the front, because Windows will not do it on its own.
    PresentParent,
}

impl Dialog {
    fn glib_date_from_chrono(date: &chrono::NaiveDate) -> gtk::glib::DateTime {
        use chrono::Datelike;
        gtk::glib::DateTime::new(
            &TimeZone::local(),
            date.year(),
            date.month() as i32,
            date.day() as i32,
            0,
            0,
            0.,
        )
        .expect("valid date")
    }

    fn chrono_date_from_glib(date: &gtk::glib::DateTime) -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(
            date.year(),
            date.month() as u32,
            date.day_of_month() as u32,
        )
        .expect("valid date")
    }

    fn generate_selected_date_text(&self) -> String {
        format!(
            "Première semaine : lundi {}",
            self.start_date.monday().format("%d/%m/%Y")
        )
    }

    fn clear_button_tooltip(&self) -> &'static str {
        if self.has_initial_date {
            "Effacer la date de début du planning"
        } else {
            "Aucune date de début n'est définie"
        }
    }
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
            set_title: Some("Première semaine du planning"),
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
                        set_title: "Première semaine du planning",
                    },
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
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 10,
                    set_margin_all: 12,
                    #[name(calendar)]
                    gtk::Calendar {
                        #[track(model.update_date)]
                        select_day: &Self::glib_date_from_chrono(&model.current_selected_date),
                        connect_day_selected[sender] => move |widget| {
                            let current_date = widget.date();
                            sender.input(DialogInput::Select(
                                Self::chrono_date_from_glib(&current_date)
                            ))
                        },
                        connect_next_month[sender] => move |widget| {
                            let current_date = widget.date();
                            sender.input(DialogInput::Select(
                                Self::chrono_date_from_glib(&current_date)
                            ))
                        },
                        connect_prev_month[sender] => move |widget| {
                            let current_date = widget.date();
                            sender.input(DialogInput::Select(
                                Self::chrono_date_from_glib(&current_date)
                            ))
                        },
                        connect_next_year[sender] => move |widget| {
                            let current_date = widget.date();
                            sender.input(DialogInput::Select(
                                Self::chrono_date_from_glib(&current_date)
                            ))
                        },
                        connect_prev_year[sender] => move |widget| {
                            let current_date = widget.date();
                            sender.input(DialogInput::Select(
                                Self::chrono_date_from_glib(&current_date)
                            ))
                        },
                    },
                    gtk::Label {
                        add_css_class: "heading",
                        set_use_markup: false,
                        #[watch]
                        set_label: &model.generate_selected_date_text(),
                    },
                    gtk::Separator {
                        set_orientation: gtk::Orientation::Horizontal,
                    },
                    gtk::Button {
                        add_css_class: "flat",
                        add_css_class: "error",
                        set_hexpand: true,
                        #[watch]
                        set_sensitive: model.has_initial_date,
                        #[watch]
                        set_tooltip_text: Some(model.clear_button_tooltip()),
                        connect_clicked => DialogInput::Clear,
                        adw::ButtonContent {
                            set_icon_name: "edit-delete-symbolic",
                            set_label: "Effacer la date de début",
                        },
                    },
                }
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
            has_initial_date: false,
            start_date: collomatique_time::WeekStart::new(
                chrono::NaiveDate::from_ymd_opt(2025, 9, 1).unwrap(),
            )
            .unwrap(),
            current_selected_date: chrono::NaiveDate::from_ymd_opt(2025, 9, 1).unwrap(),
            update_date: false,
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.update_date = false;
        self.move_front = false;
        match msg {
            DialogInput::Show(date) => {
                self.hidden = false;
                self.move_front = true;
                self.has_initial_date = date.is_some();
                self.start_date = date.unwrap_or_else(collomatique_time::WeekStart::from_today);
                self.current_selected_date = *self.start_date.monday();
                self.update_date = true;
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
                        .output(DialogOutput::Accepted(Some(self.start_date.clone())))
                        .unwrap();
                }
            }
            DialogInput::Clear => {
                if !self.hidden && self.has_initial_date {
                    self.hidden = true;
                    sender.output(DialogOutput::PresentParent).unwrap();
                    sender.output(DialogOutput::Accepted(None)).unwrap();
                }
            }
            DialogInput::Select(date) => {
                self.start_date = collomatique_time::WeekStart::round_from(date);
                self.current_selected_date = date;
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        widgets.calendar.clear_marks();
        if self.start_date.monday().month0() == self.current_selected_date.month0() {
            widgets.calendar.mark_day(self.start_date.monday().day());
        }
    }
}
