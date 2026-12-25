//! Compact modal dialog to duplicate a group list with a new name.

use std::num::NonZeroU32;

use adw::prelude::{EditableExt, EntryRowExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, ButtonExt, GridExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::gtk::pango;
use relm4::{ComponentParts, ComponentSender, SimpleComponent, adw, gtk};

use collomatique_state_colloscopes::colloscope_params::Parameters;
use collomatique_state_colloscopes::colloscopes::Colloscope;
use collomatique_state_colloscopes::{GroupListId, NonEmptyRangeInclusive};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateDialogData {
    pub source_id: GroupListId,
    pub source_name: String,
    pub suggested_name: String,
    pub group_count: usize,
    pub custom_named_group_count: usize,
    pub students_per_group: NonEmptyRangeInclusive<NonZeroU32>,
    pub placed_student_count: usize,
}

impl DuplicateDialogData {
    pub fn from_document(
        source_id: GroupListId,
        params: &Parameters,
        colloscope: &Colloscope,
    ) -> Option<Self> {
        let source = params.group_lists.group_list_map.get(&source_id)?;
        let source_params = source.params();

        let suggested_name = collomatique_ops::disambiguate_group_list_name(
            &source_params.name,
            params
                .group_lists
                .group_list_map
                .iter()
                .map(|(_, gl)| gl.params().name.as_str()),
        );

        let group_count = source_params.group_names.len();
        let custom_named_group_count = source_params
            .group_names
            .iter()
            .filter(|n| n.is_some())
            .count();
        let placed_student_count = colloscope.group_list(source_id).map_or(0, |placements| {
            placements
                .values()
                .filter(|&&g| (g as usize) < group_count)
                .count()
        });

        Some(Self {
            source_id,
            source_name: source_params.name.clone(),
            suggested_name,
            group_count,
            custom_named_group_count,
            students_per_group: source_params.students_per_group.clone(),
            placed_student_count,
        })
    }

    pub fn structure_summary(&self) -> String {
        format_structure_summary(
            self.group_count,
            self.custom_named_group_count,
            &self.students_per_group,
        )
    }

    pub fn placements_summary(&self) -> String {
        format_placements_summary(self.placed_student_count)
    }
}

pub fn format_structure_summary(
    group_count: usize,
    custom_named_group_count: usize,
    students_per_group: &NonEmptyRangeInclusive<NonZeroU32>,
) -> String {
    let group_word = if group_count <= 1 {
        "groupe"
    } else {
        "groupes"
    };
    let group_part = if custom_named_group_count == 0 {
        format!("{group_count} {group_word}")
    } else if custom_named_group_count == 1 {
        format!("{group_count} {group_word} (1 nommé)")
    } else {
        format!("{group_count} {group_word} ({custom_named_group_count} nommés)")
    };

    let start = students_per_group.start().get();
    let end = students_per_group.end().get();
    let size_part = if start == end {
        let student_word = if start == 1 { "élève" } else { "élèves" };
        format!("{start} {student_word} / groupe")
    } else {
        format!("{start} à {end} élèves / groupe")
    };

    format!("{group_part} · {size_part}")
}

pub fn format_placements_summary(placed_student_count: usize) -> String {
    match placed_student_count {
        0 => String::from("Aucun élève affecté"),
        1 => String::from("1 élève affecté"),
        n => format!("{n} élèves affectés"),
    }
}

pub struct Dialog {
    hidden: bool,
    move_front: bool,
    should_redraw: bool,

    data: Option<DuplicateDialogData>,
    selected_name: String,
}

impl Dialog {
    fn source_name(&self) -> &str {
        self.data
            .as_ref()
            .map(|d| d.source_name.as_str())
            .unwrap_or("")
    }

    fn structure_summary(&self) -> String {
        self.data
            .as_ref()
            .map(DuplicateDialogData::structure_summary)
            .unwrap_or_default()
    }

    fn placements_summary(&self) -> String {
        self.data
            .as_ref()
            .map(DuplicateDialogData::placements_summary)
            .unwrap_or_default()
    }
}

#[derive(Debug)]
pub enum DialogInput {
    Show(DuplicateDialogData),
    Cancel,
    Accept,
    UpdateName(String),
}

#[derive(Debug)]
pub enum DialogOutput {
    Accepted(GroupListId, String),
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
            set_title: Some("Dupliquer la liste de groupes"),
            // Reset AdwWindow's built-in 360x200 minimum size so this compact
            // dialog hugs its content vertically.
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
                    pack_start = &gtk::Button {
                        set_label: "Annuler",
                        connect_clicked => DialogInput::Cancel,
                    },
                    pack_end = &gtk::Button {
                        set_label: "Dupliquer",
                        add_css_class: "suggested-action",
                        connect_clicked => DialogInput::Accept,
                    },
                },
                #[wrap(Some)]
                set_content = &gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_hexpand: true,
                    set_valign: gtk::Align::Start,
                    set_width_request: 440,
                    set_margin_top: 16,
                    set_margin_bottom: 20,
                    set_margin_start: 16,
                    set_margin_end: 16,
                    set_spacing: 18,

                    adw::PreferencesGroup {
                        set_hexpand: true,

                        #[name(name_entry)]
                        adw::EntryRow {
                            set_hexpand: true,
                            set_use_markup: false,
                            set_title: "Nom de la liste",
                            #[track(model.should_redraw)]
                            set_text: &model.selected_name,
                            connect_text_notify[sender] => move |widget| {
                                let text: String = widget.text().into();
                                sender.input(DialogInput::UpdateName(text));
                            },
                            connect_entry_activated => DialogInput::Accept,
                        },
                    },

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_hexpand: true,
                        set_margin_start: 4,
                        set_margin_end: 4,
                        set_spacing: 10,

                        gtk::Label {
                            add_css_class: "caption-heading",
                            add_css_class: "dimmed",
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_label: "Paramètres copiés",
                        },

                        gtk::Grid {
                            set_hexpand: true,
                            set_column_spacing: 18,
                            set_row_spacing: 6,

                            attach[0, 0, 1, 1] = &gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Start,
                                set_valign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Liste source",
                            },
                            attach[1, 0, 1, 1] = &gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Fill,
                                set_valign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_hexpand: true,
                                set_ellipsize: pango::EllipsizeMode::End,
                                #[watch]
                                set_label: model.source_name(),
                                #[watch]
                                set_tooltip_text: Some(model.source_name()),
                            },

                            attach[0, 1, 1, 1] = &gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Start,
                                set_valign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Structure",
                            },
                            attach[1, 1, 1, 1] = &gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Fill,
                                set_valign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_hexpand: true,
                                set_ellipsize: pango::EllipsizeMode::End,
                                #[watch]
                                set_label: &model.structure_summary(),
                                #[watch]
                                set_tooltip_text: Some(&model.structure_summary()),
                            },

                            attach[0, 2, 1, 1] = &gtk::Label {
                                add_css_class: "dimmed",
                                set_halign: gtk::Align::Start,
                                set_valign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_label: "Affectations",
                            },
                            attach[1, 2, 1, 1] = &gtk::Label {
                                set_use_markup: false,
                                set_halign: gtk::Align::Fill,
                                set_valign: gtk::Align::Start,
                                set_xalign: 0.0,
                                set_hexpand: true,
                                set_ellipsize: pango::EllipsizeMode::End,
                                #[watch]
                                set_label: &model.placements_summary(),
                            },
                        },

                        gtk::Label {
                            add_css_class: "dimmed",
                            add_css_class: "caption",
                            set_halign: gtk::Align::Start,
                            set_xalign: 0.0,
                            set_margin_top: 2,
                            set_label: "Les associations aux matières ne sont pas copiées.",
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
            should_redraw: false,
            data: None,
            selected_name: String::new(),
        };

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: Self::Input, sender: ComponentSender<Self>) {
        self.should_redraw = false;
        self.move_front = false;
        match msg {
            DialogInput::Show(data) => {
                self.hidden = false;
                self.move_front = true;
                self.should_redraw = true;
                self.selected_name = data.suggested_name.clone();
                self.data = Some(data);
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
                    if let Some(source_id) = self.data.as_ref().map(|d| d.source_id) {
                        sender
                            .output(DialogOutput::Accepted(
                                source_id,
                                self.selected_name.clone(),
                            ))
                            .unwrap();
                    }
                }
            }
            DialogInput::UpdateName(name) => {
                if self.selected_name == name {
                    return;
                }
                self.selected_name = name;
            }
        }
    }

    fn post_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        if self.move_front {
            widgets.root_window.present();
        }
        if self.should_redraw {
            widgets.name_entry.grab_focus();
            widgets.name_entry.select_region(0, -1);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use collomatique_state::Id;
    use collomatique_state_colloscopes::group_lists::{GroupList, GroupListParameters};
    use collomatique_state_colloscopes::ids::StudentId;
    use non_empty_string::NonEmptyString;

    use super::*;

    fn gl(n: u64) -> GroupListId {
        unsafe { GroupListId::new(n) }
    }

    fn st(n: u64) -> StudentId {
        unsafe { StudentId::new(n) }
    }

    fn range(start: u32, end: u32) -> NonEmptyRangeInclusive<NonZeroU32> {
        NonEmptyRangeInclusive::new(NonZeroU32::new(start).unwrap()..=NonZeroU32::new(end).unwrap())
            .unwrap()
    }

    #[test]
    fn format_structure_summary_singular_and_plural() {
        assert_eq!(
            format_structure_summary(1, 0, &range(1, 1)),
            "1 groupe · 1 élève / groupe"
        );
        assert_eq!(
            format_structure_summary(1, 1, &range(3, 3)),
            "1 groupe (1 nommé) · 3 élèves / groupe"
        );
        assert_eq!(
            format_structure_summary(16, 0, &range(2, 3)),
            "16 groupes · 2 à 3 élèves / groupe"
        );
        assert_eq!(
            format_structure_summary(16, 4, &range(2, 3)),
            "16 groupes (4 nommés) · 2 à 3 élèves / groupe"
        );
        assert_eq!(
            format_structure_summary(0, 0, &range(2, 2)),
            "0 groupe · 2 élèves / groupe"
        );
    }

    #[test]
    fn format_placements_summary_zero_one_many() {
        assert_eq!(format_placements_summary(0), "Aucun élève affecté");
        assert_eq!(format_placements_summary(1), "1 élève affecté");
        assert_eq!(format_placements_summary(24), "24 élèves affectés");
    }

    #[test]
    fn from_document_returns_none_for_missing_id() {
        let params = Parameters::default();
        let colloscope = Colloscope::default();
        assert!(DuplicateDialogData::from_document(gl(99), &params, &colloscope).is_none());
    }

    #[test]
    fn from_document_computes_disambiguated_name_structure_and_placements() {
        let mut params = Parameters::default();
        let id1 = gl(1);
        let id2 = gl(2);

        params.group_lists.group_list_map.insert(
            id1,
            GroupList::from_params(GroupListParameters {
                name: String::from("Maths & Info"),
                students_per_group: range(2, 3),
                group_names: vec![
                    Some(NonEmptyString::new(String::from("Alpha")).unwrap()),
                    None,
                    Some(NonEmptyString::new(String::from("Gamma")).unwrap()),
                ],
            }),
        );
        params.group_lists.group_list_map.insert(
            id2,
            GroupList::from_params(GroupListParameters {
                name: String::from("Maths & Info (2)"),
                students_per_group: range(2, 3),
                group_names: vec![None; 2],
            }),
        );

        let mut colloscope = Colloscope::default();
        colloscope.set_group_list(
            id1,
            BTreeMap::from([
                (st(1), 0),
                (st(2), 1),
                (st(3), 2),
                // Out-of-bounds group index should not be counted.
                (st(4), 3),
            ]),
        );

        let data = DuplicateDialogData::from_document(id1, &params, &colloscope)
            .expect("source list exists");

        assert_eq!(data.source_id, id1);
        assert_eq!(data.source_name, "Maths & Info");
        assert_eq!(data.suggested_name, "Maths & Info (3)");
        assert_eq!(data.group_count, 3);
        assert_eq!(data.custom_named_group_count, 2);
        assert_eq!(data.students_per_group, range(2, 3));
        assert_eq!(data.placed_student_count, 3);
        assert_eq!(
            data.structure_summary(),
            "3 groupes (2 nommés) · 2 à 3 élèves / groupe"
        );
        assert_eq!(data.placements_summary(), "3 élèves affectés");
    }

    #[test]
    fn from_document_without_placements() {
        let mut params = Parameters::default();
        let id1 = gl(1);

        params.group_lists.group_list_map.insert(
            id1,
            GroupList::from_params(GroupListParameters {
                name: String::from("Physique"),
                students_per_group: range(3, 3),
                group_names: vec![None],
            }),
        );

        let colloscope = Colloscope::default();
        let data = DuplicateDialogData::from_document(id1, &params, &colloscope)
            .expect("source list exists");

        assert_eq!(data.suggested_name, "Physique (2)");
        assert_eq!(data.placed_student_count, 0);
        assert_eq!(data.structure_summary(), "1 groupe · 3 élèves / groupe");
        assert_eq!(data.placements_summary(), "Aucun élève affecté");
    }
}
