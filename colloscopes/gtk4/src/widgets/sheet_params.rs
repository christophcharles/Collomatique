//! The import parameters of a tabular document, with a live preview.
//!
//! One widget covers both kinds of document. It shows the encoding and the
//! column separator of a CSV file, or the sheet list of a calc document,
//! following whatever was loaded into it; the header line and the rows to
//! import are asked for in both cases.
//!
//! Every parameter change re-reads the document. The files are small enough
//! that doing it on the main thread is not felt, and it keeps the preview and
//! the parameters impossible to desynchronise.

use std::path::Path;

use encoding_rs::Encoding;
use gtk::prelude::{
    AdjustmentExt, BoxExt, ButtonExt, CheckButtonExt, EditableExt, EntryExt, OrientableExt,
    ScrollableExt, SelectionModelExt, ToggleButtonExt, WidgetExt,
};
use relm4::gtk;
use relm4::{
    Component, ComponentController, ComponentParts, ComponentSender, Controller, RelmWidgetExt,
};

use collomatique_sheets::{
    CalcOptions, CalcWorkbook, Cell, ColId, CsvOptions, RowId, Sheet, format_row_selection,
    read_csv,
};

use crate::tools::dynamic_column_view::{DynamicColumnView, LabelColumn};
use crate::widgets::droplist;

/// An open calc document, on its way to the widget.
///
/// A workbook is not `Debug`, and a component input must be, so it travels
/// wrapped in this.
pub struct CalcPayload {
    pub workbook: CalcWorkbook,
}

impl std::fmt::Debug for CalcPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CalcPayload")
            .field("sheets", &self.workbook.sheet_names())
            .finish()
    }
}

/// Format-specific parameters used to read a tabular document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SheetSourceParams {
    Csv {
        encoding: &'static Encoding,
        delimiter: u8,
    },
    Calc {
        sheet_name: String,
    },
}

/// All parameters chosen by the user to read a tabular document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetReadParams {
    pub source: SheetSourceParams,
    pub first_row_is_header: bool,
    pub row_selection: Option<String>,
}

impl SheetReadParams {
    /// Builds the CLI arguments (`sys.argv[1:]`) describing how to read `file_path`.
    ///
    /// Option values beginning with `'-'` are emitted in `--opt=value` form so
    /// Python's `argparse` never misinterprets them as flags (e.g. `--delimiter=-`
    /// or `--sheet=-v`). Likewise, a `file_path` beginning with `'-'` is placed
    /// after `"--"` once all options (including optional `--verbose`) have been
    /// emitted.
    pub fn to_cli_args(&self, file_path: &Path, verbose: bool) -> Vec<String> {
        let file_str = file_path.to_string_lossy().into_owned();
        let mut trailing_file = None;

        let mut args = Vec::new();
        if file_str.starts_with('-') {
            trailing_file = Some(file_str);
        } else {
            args.push(file_str);
        }

        match &self.source {
            SheetSourceParams::Csv {
                encoding,
                delimiter,
            } => {
                push_cli_option(&mut args, "--encoding", encoding.name());
                let delimiter_str = char::from(*delimiter).to_string();
                push_cli_option(&mut args, "--delimiter", &delimiter_str);
            }
            SheetSourceParams::Calc { sheet_name } => {
                push_cli_option(&mut args, "--sheet", sheet_name);
            }
        }
        if self.first_row_is_header {
            args.push(String::from("--header-row"));
            args.push(String::from("1"));
        } else {
            args.push(String::from("--no-header"));
        }
        if let Some(rows) = &self.row_selection {
            push_cli_option(&mut args, "--rows", rows);
        }
        if verbose {
            args.push(String::from("--verbose"));
        }

        if let Some(file_str) = trailing_file {
            args.push(String::from("--"));
            args.push(file_str);
        }

        args
    }
}

fn push_cli_option(args: &mut Vec<String>, flag: &str, value: &str) {
    if value.starts_with('-') {
        args.push(format!("{flag}={value}"));
    } else {
        args.push(flag.to_owned());
        args.push(value.to_owned());
    }
}

/// Which rows of the document are wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportType {
    Whole,
    Lines,
    Selected,
}

#[derive(Debug)]
pub enum WidgetInput {
    /// Shows the CSV parameters and reads these bytes with them.
    ///
    /// `guessed` only pre-selects the encoding dropdown — the user always has
    /// the last word on it.
    LoadCsv {
        bytes: Vec<u8>,
        guessed: &'static Encoding,
    },
    /// Shows the calc parameters and reads the first sheet of the workbook.
    LoadCalc(CalcPayload),
    /// Emits the rows the user settled on, as [`WidgetOutput::Finished`].
    Finish,

    UpdateEncoding(Option<usize>),
    UpdateSheet(Option<usize>),
    UpdateDelimiterEntry(String),
    UpdateDelimiterUseTab(bool),
    UpdateHasHeaders(bool),
    UpdateShowLineNumbers(bool),
    UpdateImportType(ImportType),
    UpdateLineMin(u32),
    UpdateLineMax(u32),
    SelectionChanged,
}

#[derive(Debug)]
pub enum WidgetOutput {
    /// Whether the current parameters yield at least one row to import.
    ValidityChanged(bool),
    Finished {
        sheet: Sheet,
        params: SheetReadParams,
    },
}

/// The document the parameters apply to.
enum Source {
    None,
    /// The bytes are kept, not the path: changing the encoding or the separator
    /// re-reads them without touching the disk again.
    Csv {
        bytes: Vec<u8>,
    },
    Calc(CalcPayload),
}

enum ParseState {
    None,
    Parsed(Sheet),
    Error(String),
}

pub struct Widget {
    source: Source,
    parse: ParseState,
    last_validity: Option<bool>,

    encodings: Vec<(String, &'static Encoding)>,
    encoding_index: usize,
    delimiter_entry: String,
    delimiter_use_tab: bool,
    sheet_index: usize,
    first_row_is_header: bool,

    show_line_numbers: bool,
    import_type: ImportType,
    /// The first and last line numbers the document offers, or `None` when
    /// there is nothing to import.
    line_bounds: Option<(u32, u32)>,
    line_min: u32,
    line_max: u32,

    column_view: DynamicColumnView<PreviewRow, gtk::MultiSelection>,
    encoding_droplist: Controller<droplist::Widget>,
    sheet_droplist: Controller<droplist::Widget>,
}

#[relm4::component(pub)]
impl Component for Widget {
    type Input = WidgetInput;
    type Output = WidgetOutput;
    type Init = ();
    type CommandOutput = ();

    view! {
        #[root]
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            set_spacing: 10,
            set_margin_all: 15,

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 10,
                #[watch]
                set_visible: model.is_csv(),

                gtk::Label {
                    set_label: "Encodage :",
                },
                append: model.encoding_droplist.widget(),
                gtk::Box {
                    set_hexpand: true,
                },
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 10,
                #[watch]
                set_visible: model.is_csv(),

                gtk::Label {
                    set_label: "Séparateur de colonnes :",
                },
                #[name(delimiter_entry)]
                gtk::Entry {
                    set_hexpand: true,
                    set_max_length: 1,
                    set_placeholder_text: Some("Séparateur de colonnes du CSV"),
                    #[watch]
                    set_sensitive: !model.delimiter_use_tab,
                    #[track(model.delimiter_entry != delimiter_entry.text().as_str())]
                    set_text: &model.delimiter_entry,
                    connect_changed[sender] => move |entry| {
                        let text: String = entry.text().into();
                        sender.input(WidgetInput::UpdateDelimiterEntry(text));
                    },
                },
                #[name(tab_toggle)]
                gtk::ToggleButton {
                    set_label: "Utiliser une tabulation",
                    #[track(model.delimiter_use_tab != tab_toggle.is_active())]
                    set_active: model.delimiter_use_tab,
                    connect_toggled[sender] => move |button| {
                        sender.input(WidgetInput::UpdateDelimiterUseTab(button.is_active()));
                    },
                },
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 10,
                #[watch]
                set_visible: model.is_calc(),

                gtk::Label {
                    set_label: "Feuille :",
                },
                append: model.sheet_droplist.widget(),
                gtk::Box {
                    set_hexpand: true,
                },
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 10,

                gtk::Label {
                    set_label: "La première ligne contient les en-têtes de colonne :",
                    set_hexpand: true,
                    set_halign: gtk::Align::Start,
                },
                #[name(header_switch)]
                gtk::Switch {
                    set_valign: gtk::Align::Center,
                    #[track(model.first_row_is_header != header_switch.is_active())]
                    set_active: model.first_row_is_header,
                    connect_state_set[sender] => move |_widget, state| {
                        sender.input(WidgetInput::UpdateHasHeaders(state));
                        gtk::glib::Propagation::Proceed
                    },
                },
            },

            gtk::Frame {
                set_vexpand: true,

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 5,
                        #[watch]
                        set_visible: model.is_parsed(),

                        gtk::ScrolledWindow {
                            set_hexpand: true,
                            set_vexpand: true,
                            set_policy: (gtk::PolicyType::Automatic, gtk::PolicyType::Automatic),

                            #[local_ref]
                            column_view_widget -> gtk::ColumnView {
                                set_reorderable: false,
                                set_enable_rubberband: true,
                                set_show_row_separators: true,
                                set_show_column_separators: true,
                            },
                        },
                        gtk::Separator {
                            set_orientation: gtk::Orientation::Horizontal,
                        },
                        gtk::Box {
                            set_orientation: gtk::Orientation::Horizontal,
                            set_spacing: 10,

                            gtk::Label {
                                set_margin_all: 5,
                                set_label: "Afficher les numéros de ligne :",
                                set_hexpand: true,
                                set_halign: gtk::Align::Start,
                            },
                            #[name(line_numbers_switch)]
                            gtk::Switch {
                                set_margin_all: 5,
                                set_valign: gtk::Align::Center,
                                #[track(model.show_line_numbers != line_numbers_switch.is_active())]
                                set_active: model.show_line_numbers,
                                connect_state_set[sender] => move |_widget, state| {
                                    sender.input(WidgetInput::UpdateShowLineNumbers(state));
                                    gtk::glib::Propagation::Proceed
                                },
                            },
                        },
                    },

                    gtk::Box {
                        #[watch]
                        set_visible: model.error_message().is_some(),

                        gtk::Label {
                            set_hexpand: true,
                            set_vexpand: true,
                            set_halign: gtk::Align::Center,
                            set_wrap: true,
                            #[watch]
                            set_label: &format!(
                                "Erreur : {}",
                                model.error_message().unwrap_or_default(),
                            ),
                        },
                    },
                },
            },

            gtk::Box {
                set_orientation: gtk::Orientation::Horizontal,
                set_spacing: 15,

                gtk::Label {
                    set_label: "Importer :",
                    set_halign: gtk::Align::Start,
                },
                #[name(import_group)]
                gtk::CheckButton {
                    set_label: Some("Tout le document"),
                    #[watch]
                    set_active: model.import_type == ImportType::Whole,
                    #[watch]
                    set_sensitive: model.is_parsed(),
                    connect_toggled[sender] => move |button| {
                        if button.is_active() {
                            sender.input(WidgetInput::UpdateImportType(ImportType::Whole));
                        }
                    },
                },
                gtk::Box {
                    set_hexpand: true,
                },
                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    set_spacing: 5,

                    gtk::CheckButton {
                        set_group: Some(&import_group),
                        set_label: Some("Les lignes"),
                        #[watch]
                        set_active: model.import_type == ImportType::Lines,
                        #[watch]
                        set_sensitive: model.is_parsed(),
                        connect_toggled[sender] => move |button| {
                            if button.is_active() {
                                sender.input(WidgetInput::UpdateImportType(ImportType::Lines));
                            }
                        },
                    },
                    #[name(line_min_spin)]
                    gtk::SpinButton {
                        // Setting the range clamps the value, and clamping emits
                        // `value_changed` just like a click would: without blocking, the
                        // two spin buttons answer each other's messages forever.
                        #[watch]
                        #[block_signal(line_min_changed)]
                        set_range: (
                            model.line_bounds.map_or(1., |bounds| bounds.0.into()),
                            model.line_max.into(),
                        ),
                        #[track(model.line_min != line_min_spin.value() as u32)]
                        #[block_signal(line_min_changed)]
                        set_value: model.line_min.into(),
                        #[watch]
                        set_sensitive: model.line_bounds.is_some(),
                        set_increments: (1., 5.),
                        set_wrap: false,
                        set_snap_to_ticks: true,
                        connect_value_changed[sender] => move |button| {
                            sender.input(WidgetInput::UpdateLineMin(button.value() as u32));
                        } @line_min_changed,
                    },
                    gtk::Label {
                        set_label: "à",
                    },
                    #[name(line_max_spin)]
                    gtk::SpinButton {
                        #[watch]
                        #[block_signal(line_max_changed)]
                        set_range: (
                            model.line_min.into(),
                            model.line_bounds.map_or(1., |bounds| bounds.1.into()),
                        ),
                        #[track(model.line_max != line_max_spin.value() as u32)]
                        #[block_signal(line_max_changed)]
                        set_value: model.line_max.into(),
                        #[watch]
                        set_sensitive: model.line_bounds.is_some(),
                        set_increments: (1., 5.),
                        set_wrap: false,
                        set_snap_to_ticks: true,
                        connect_value_changed[sender] => move |button| {
                            sender.input(WidgetInput::UpdateLineMax(button.value() as u32));
                        } @line_max_changed,
                    },
                },
                gtk::Box {
                    set_hexpand: true,
                },
                gtk::CheckButton {
                    set_group: Some(&import_group),
                    set_label: Some("Les lignes sélectionnées"),
                    #[watch]
                    set_active: model.import_type == ImportType::Selected,
                    #[watch]
                    set_sensitive: model.is_parsed(),
                    connect_toggled[sender] => move |button| {
                        if button.is_active() {
                            sender.input(WidgetInput::UpdateImportType(ImportType::Selected));
                        }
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
        let encoding_droplist = droplist::Widget::builder()
            .launch(droplist::WidgetParams {
                initial_list: vec![],
                initial_selected: None,
                enable_search: false,
                width_request: 250,
            })
            .forward(sender.input_sender(), |msg| match msg {
                droplist::WidgetOutput::SelectionChanged(num) => WidgetInput::UpdateEncoding(num),
            });
        let sheet_droplist = droplist::Widget::builder()
            .launch(droplist::WidgetParams {
                initial_list: vec![],
                initial_selected: None,
                enable_search: false,
                width_request: 250,
            })
            .forward(sender.input_sender(), |msg| match msg {
                droplist::WidgetOutput::SelectionChanged(num) => WidgetInput::UpdateSheet(num),
            });

        let column_view: DynamicColumnView<PreviewRow, gtk::MultiSelection> =
            DynamicColumnView::new();
        {
            let sender = sender.clone();
            column_view
                .selection_model
                .connect_selection_changed(move |_, _, _| {
                    sender.input(WidgetInput::SelectionChanged);
                });
        }

        let model = Widget {
            source: Source::None,
            parse: ParseState::None,
            last_validity: None,
            encodings: encoding_choices(encoding_rs::UTF_8),
            encoding_index: 0,
            delimiter_entry: String::from(";"),
            delimiter_use_tab: false,
            sheet_index: 0,
            first_row_is_header: true,
            show_line_numbers: true,
            import_type: ImportType::Whole,
            line_bounds: None,
            line_min: 1,
            line_max: 1,
            column_view,
            encoding_droplist,
            sheet_droplist,
        };

        let column_view_widget = &model.column_view.view;
        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            WidgetInput::LoadCsv { bytes, guessed } => {
                self.encodings = encoding_choices(guessed);
                self.encoding_index = self
                    .encodings
                    .iter()
                    .position(|(_, encoding)| std::ptr::eq(*encoding, guessed))
                    .unwrap_or(0);
                self.encoding_droplist
                    .sender()
                    .send(droplist::WidgetInput::UpdateList(
                        self.encodings
                            .iter()
                            .map(|(label, _)| label.clone())
                            .collect(),
                        Some(self.encoding_index),
                    ))
                    .unwrap();
                self.delimiter_entry = String::from(";");
                self.delimiter_use_tab = false;
                self.reset_common_parameters();

                self.last_validity = None;
                self.source = Source::Csv { bytes };
                self.reparse(&sender, true);
            }
            WidgetInput::LoadCalc(payload) => {
                let names = payload.workbook.sheet_names().to_vec();
                self.sheet_index = 0;
                self.sheet_droplist
                    .sender()
                    .send(droplist::WidgetInput::UpdateList(names, Some(0)))
                    .unwrap();
                self.reset_common_parameters();

                self.last_validity = None;
                self.source = Source::Calc(payload);
                self.reparse(&sender, true);
            }
            WidgetInput::UpdateEncoding(index) => {
                let Some(index) = index else {
                    return;
                };
                if index == self.encoding_index {
                    return;
                }
                self.encoding_index = index;
                self.reparse(&sender, false);
            }
            WidgetInput::UpdateSheet(index) => {
                let Some(index) = index else {
                    return;
                };
                if index == self.sheet_index {
                    return;
                }
                self.sheet_index = index;
                self.reparse(&sender, true);
            }
            WidgetInput::UpdateDelimiterEntry(text) => {
                if text == self.delimiter_entry {
                    return;
                }
                self.delimiter_entry = text;
                self.reparse(&sender, false);
            }
            WidgetInput::UpdateDelimiterUseTab(use_tab) => {
                if use_tab == self.delimiter_use_tab {
                    return;
                }
                self.delimiter_use_tab = use_tab;
                self.reparse(&sender, false);
            }
            WidgetInput::UpdateHasHeaders(has_headers) => {
                if has_headers == self.first_row_is_header {
                    return;
                }
                self.first_row_is_header = has_headers;
                self.reparse(&sender, false);
            }
            WidgetInput::UpdateShowLineNumbers(show) => {
                if show == self.show_line_numbers {
                    return;
                }
                self.show_line_numbers = show;
                self.rebuild_preview(false);
                self.sync_validity(&sender);
            }
            WidgetInput::UpdateImportType(import_type) => {
                self.import_type = import_type;
                self.sync_validity(&sender);
            }
            WidgetInput::UpdateLineMin(line_min) => {
                self.line_min = line_min;
                self.sync_validity(&sender);
            }
            WidgetInput::UpdateLineMax(line_max) => {
                self.line_max = line_max;
                self.sync_validity(&sender);
            }
            WidgetInput::SelectionChanged => {
                self.sync_validity(&sender);
            }
            WidgetInput::Finish => {
                if !self.is_valid() {
                    return;
                }
                let ParseState::Parsed(sheet) = &self.parse else {
                    return;
                };

                let columns: Vec<ColId> = sheet.column_ids().collect();
                let rows = match self.import_type {
                    ImportType::Whole => sheet.row_ids().collect(),
                    ImportType::Lines => sheet
                        .row_ids()
                        .filter(|row| {
                            let number = line_number(*row);
                            self.line_min <= number && number <= self.line_max
                        })
                        .collect(),
                    ImportType::Selected => self.selected_rows(),
                };

                let source = match &self.source {
                    Source::None => return,
                    Source::Csv { .. } => {
                        let Ok(delimiter) = self.delimiter() else {
                            return;
                        };
                        SheetSourceParams::Csv {
                            encoding: self.encodings[self.encoding_index].1,
                            delimiter,
                        }
                    }
                    Source::Calc(payload) => {
                        let Some(sheet_name) = payload.workbook.sheet_names().get(self.sheet_index)
                        else {
                            return;
                        };
                        SheetSourceParams::Calc {
                            sheet_name: sheet_name.clone(),
                        }
                    }
                };

                let row_selection = match self.import_type {
                    ImportType::Whole => None,
                    ImportType::Lines | ImportType::Selected => Some(format_row_selection(&rows)),
                };

                let params = SheetReadParams {
                    source,
                    first_row_is_header: self.first_row_is_header,
                    row_selection,
                };

                let extract = sheet
                    .subtable(&rows, &columns)
                    .expect("the rows and columns are the sheet's own");
                sender
                    .output(WidgetOutput::Finished {
                        sheet: extract,
                        params,
                    })
                    .unwrap();
            }
        }
    }
}

impl Widget {
    fn is_csv(&self) -> bool {
        matches!(self.source, Source::Csv { .. })
    }

    fn is_calc(&self) -> bool {
        matches!(self.source, Source::Calc(_))
    }

    fn is_parsed(&self) -> bool {
        matches!(self.parse, ParseState::Parsed(_))
    }

    /// Whether the current parameters yield at least one row to import.
    fn is_valid(&self) -> bool {
        let ParseState::Parsed(sheet) = &self.parse else {
            return false;
        };
        match self.import_type {
            ImportType::Whole => sheet.row_count() > 0,
            ImportType::Lines => sheet.row_ids().any(|row| {
                let number = line_number(row);
                self.line_min <= number && number <= self.line_max
            }),
            ImportType::Selected => !self.selected_rows().is_empty(),
        }
    }

    fn sync_validity(&mut self, sender: &ComponentSender<Self>) {
        let valid = self.is_valid();
        if self.last_validity != Some(valid) {
            self.last_validity = Some(valid);
            sender.output(WidgetOutput::ValidityChanged(valid)).unwrap();
        }
    }

    fn error_message(&self) -> Option<&str> {
        match &self.parse {
            ParseState::Error(message) => Some(message.as_str()),
            _ => None,
        }
    }

    /// The parameters a new document starts with, whatever its kind.
    fn reset_common_parameters(&mut self) {
        self.first_row_is_header = true;
        self.show_line_numbers = true;
        self.import_type = ImportType::Whole;
    }

    /// The separator to read with, or why there is none.
    fn delimiter(&self) -> Result<u8, String> {
        if self.delimiter_use_tab {
            return Ok(b'\t');
        }
        match self.delimiter_entry.as_bytes() {
            [] => Err(String::from("aucun séparateur de colonnes")),
            [byte] => Ok(*byte),
            _ => Err(String::from(
                "le séparateur de colonnes doit être un caractère ASCII",
            )),
        }
    }

    /// Reads the document again with the current parameters.
    ///
    /// `fresh` says the row range is meaningless — a new document, or another
    /// sheet of the same workbook — and must be reset to the whole document.
    fn reparse(&mut self, sender: &ComponentSender<Self>, fresh: bool) {
        let first_row_is_header = self.first_row_is_header;
        let delimiter = self.delimiter();
        let encoding = self.encodings[self.encoding_index].1;
        let sheet_index = self.sheet_index;

        self.parse = match &mut self.source {
            Source::None => ParseState::None,
            Source::Csv { bytes } => match delimiter {
                Err(message) => ParseState::Error(message),
                Ok(delimiter) => {
                    let options = CsvOptions {
                        encoding,
                        delimiter,
                        first_row_is_header,
                    };
                    match read_csv(bytes, &options) {
                        Ok(sheet) => ParseState::Parsed(sheet),
                        Err(error) => ParseState::Error(error.to_string()),
                    }
                }
            },
            Source::Calc(payload) => {
                let options = CalcOptions {
                    first_row_is_header,
                };
                match payload.workbook.read_sheet(sheet_index, &options) {
                    Ok(sheet) => ParseState::Parsed(sheet),
                    Err(error) => ParseState::Error(error.to_string()),
                }
            }
        };

        self.update_line_bounds(fresh);
        self.rebuild_preview(fresh);
        self.sync_validity(sender);
    }

    /// The line numbers the document offers, and the range within them.
    ///
    /// The range the user set is kept across a parameter change as long as it
    /// still fits: turning the header line off is not a reason to forget it.
    fn update_line_bounds(&mut self, fresh: bool) {
        self.line_bounds = match &self.parse {
            ParseState::Parsed(sheet) => {
                let first = sheet.row_ids().map(line_number).min();
                let last = sheet.row_ids().map(line_number).max();
                first.zip(last)
            }
            _ => None,
        };

        match self.line_bounds {
            None => {
                self.line_min = 1;
                self.line_max = 1;
            }
            Some((first, last)) => {
                if fresh || self.line_min < first || self.line_max > last {
                    self.line_min = first;
                    self.line_max = last;
                }
            }
        }
    }

    fn rebuild_preview(&mut self, reset_vertical_scroll: bool) {
        // Reset horizontal scroll before replacing columns: GTK4's ColumnView
        // can leave its internal list view allocated at the old horizontal
        // offset when the new columns are narrower than the viewport (hiding
        // the scrollbar while leaving cells clipped off-screen until a vertical
        // scroll forces a reallocation).
        if let Some(hadj) = self.column_view.view.hadjustment() {
            hadj.set_value(0.0);
        }
        if reset_vertical_scroll {
            if let Some(vadj) = self.column_view.view.vadjustment() {
                vadj.set_value(0.0);
            }
        }

        let content = match &self.parse {
            ParseState::Parsed(sheet) => {
                let rows: Vec<PreviewRow> = sheet
                    .rows()
                    .map(|(row, cells)| PreviewRow {
                        row,
                        cells: cells.iter().map(Cell::to_string).collect(),
                    })
                    .collect();
                let titles: Vec<String> = sheet
                    .headers()
                    .enumerate()
                    .map(|(position, header)| match header {
                        Some(header) => header.to_owned(),
                        None => {
                            let column = sheet
                                .column_id_at(position)
                                .expect("the position comes from the sheet's own headers");
                            format!("Colonne {}", column.get() + 1)
                        }
                    })
                    .collect();
                Some((rows, titles))
            }
            _ => None,
        };

        self.column_view.clear_columns();
        self.column_view.clear();

        let Some((rows, titles)) = content else {
            return;
        };

        self.column_view.extend_from_iter(rows);

        if self.show_line_numbers {
            self.column_view.append_column(PreviewColumn {
                title: String::from("Ligne"),
                cell: None,
            });
        }
        for (position, title) in titles.into_iter().enumerate() {
            self.column_view.append_column(PreviewColumn {
                title,
                cell: Some(position),
            });
        }
    }

    /// The rows the user picked in the preview.
    fn selected_rows(&self) -> Vec<RowId> {
        let selection = self.column_view.selection_model.selection();

        (0..selection.size())
            .filter_map(|index| {
                let position = selection.nth(index as u32);
                let item = self.column_view.get_visible(position)?;
                let row = item.borrow().row;
                Some(row)
            })
            .collect()
    }
}

/// The line number the user reads in the document, for a row of it.
fn line_number(row: RowId) -> u32 {
    row.get() + 1
}

/// The encodings offered for a CSV file, `guessed` first when it is not one of
/// them.
///
/// The list is short on purpose: these are the ones a French export comes in.
fn encoding_choices(guessed: &'static Encoding) -> Vec<(String, &'static Encoding)> {
    let usual = [
        (String::from("Unicode (UTF-8)"), encoding_rs::UTF_8),
        (
            String::from("Europe occidentale (Windows-1252)"),
            encoding_rs::WINDOWS_1252,
        ),
        (
            String::from("Europe occidentale (ISO-8859-15)"),
            encoding_rs::ISO_8859_15,
        ),
        (String::from("Unicode (UTF-16LE)"), encoding_rs::UTF_16LE),
        (String::from("Unicode (UTF-16BE)"), encoding_rs::UTF_16BE),
    ];

    if usual
        .iter()
        .any(|(_, encoding)| std::ptr::eq(*encoding, guessed))
    {
        return usual.into();
    }

    std::iter::once((guessed.name().to_owned(), guessed))
        .chain(usual)
        .collect()
}

/// One row of the preview, holding what its cells display.
struct PreviewRow {
    row: RowId,
    cells: Vec<String>,
}

/// One column of the preview: a cell of the document, or the line number.
#[derive(Clone)]
struct PreviewColumn {
    title: String,
    cell: Option<usize>,
}

impl LabelColumn for PreviewColumn {
    type Item = PreviewRow;
    type Value = String;

    fn column_name(&self) -> String {
        self.title.clone()
    }

    fn resize_enabled(&self) -> bool {
        true
    }

    fn get_cell_value(&self, item: &Self::Item) -> Self::Value {
        match self.cell {
            None => line_number(item.row).to_string(),
            Some(position) => item.cells.get(position).cloned().unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_cli_args_csv_semicolon_with_header() {
        let params = SheetReadParams {
            source: SheetSourceParams::Csv {
                encoding: encoding_rs::UTF_8,
                delimiter: b';',
            },
            first_row_is_header: true,
            row_selection: None,
        };
        assert_eq!(
            params.to_cli_args(Path::new("/tmp/élèves.csv"), false),
            vec![
                "/tmp/élèves.csv",
                "--encoding",
                "UTF-8",
                "--delimiter",
                ";",
                "--header-row",
                "1",
            ]
        );
        assert_eq!(
            params.to_cli_args(Path::new("/tmp/élèves.csv"), true),
            vec![
                "/tmp/élèves.csv",
                "--encoding",
                "UTF-8",
                "--delimiter",
                ";",
                "--header-row",
                "1",
                "--verbose",
            ]
        );
    }

    #[test]
    fn to_cli_args_csv_tab_without_header() {
        let params = SheetReadParams {
            source: SheetSourceParams::Csv {
                encoding: encoding_rs::UTF_8,
                delimiter: b'\t',
            },
            first_row_is_header: false,
            row_selection: None,
        };
        assert_eq!(
            params.to_cli_args(Path::new("data.tsv"), false),
            vec![
                "data.tsv",
                "--encoding",
                "UTF-8",
                "--delimiter",
                "\t",
                "--no-header",
            ]
        );
    }

    #[test]
    fn to_cli_args_csv_windows_1252_with_rows() {
        let params = SheetReadParams {
            source: SheetSourceParams::Csv {
                encoding: encoding_rs::WINDOWS_1252,
                delimiter: b',',
            },
            first_row_is_header: true,
            row_selection: Some(String::from("2-10,15")),
        };
        assert_eq!(
            params.to_cli_args(Path::new("export.csv"), false),
            vec![
                "export.csv",
                "--encoding",
                "windows-1252",
                "--delimiter",
                ",",
                "--header-row",
                "1",
                "--rows",
                "2-10,15",
            ]
        );
    }

    #[test]
    fn to_cli_args_calc_unicode_sheet_with_header() {
        let params = SheetReadParams {
            source: SheetSourceParams::Calc {
                sheet_name: String::from("Élèves — MPSI 1"),
            },
            first_row_is_header: true,
            row_selection: None,
        };
        assert_eq!(
            params.to_cli_args(Path::new("/tmp/liste.xlsx"), false),
            vec![
                "/tmp/liste.xlsx",
                "--sheet",
                "Élèves — MPSI 1",
                "--header-row",
                "1",
            ]
        );
    }

    #[test]
    fn to_cli_args_calc_without_header_with_rows() {
        let params = SheetReadParams {
            source: SheetSourceParams::Calc {
                sheet_name: String::from("Feuil1"),
            },
            first_row_is_header: false,
            row_selection: Some(String::from("3-8")),
        };
        assert_eq!(
            params.to_cli_args(Path::new("classeur.ods"), false),
            vec![
                "classeur.ods",
                "--sheet",
                "Feuil1",
                "--no-header",
                "--rows",
                "3-8",
            ]
        );
    }

    #[test]
    fn to_cli_args_calc_sheet_starting_with_hyphen() {
        for sheet_name in ["-notes", "-v"] {
            let params = SheetReadParams {
                source: SheetSourceParams::Calc {
                    sheet_name: String::from(sheet_name),
                },
                first_row_is_header: true,
                row_selection: None,
            };
            assert_eq!(
                params.to_cli_args(Path::new("notes.xlsx"), false),
                vec![
                    "notes.xlsx".to_owned(),
                    format!("--sheet={sheet_name}"),
                    "--header-row".to_owned(),
                    "1".to_owned(),
                ]
            );
        }
    }

    #[test]
    fn to_cli_args_csv_hyphen_delimiter() {
        let params = SheetReadParams {
            source: SheetSourceParams::Csv {
                encoding: encoding_rs::UTF_8,
                delimiter: b'-',
            },
            first_row_is_header: true,
            row_selection: None,
        };
        assert_eq!(
            params.to_cli_args(Path::new("eleves.csv"), false),
            vec![
                "eleves.csv",
                "--encoding",
                "UTF-8",
                "--delimiter=-",
                "--header-row",
                "1",
            ]
        );
    }

    #[test]
    fn to_cli_args_hyphen_prefixed_file_path_places_file_after_double_dash() {
        let csv_params = SheetReadParams {
            source: SheetSourceParams::Csv {
                encoding: encoding_rs::UTF_8,
                delimiter: b'-',
            },
            first_row_is_header: true,
            row_selection: Some(String::from("2-5")),
        };
        assert_eq!(
            csv_params.to_cli_args(Path::new("-eleves.csv"), false),
            vec![
                "--encoding",
                "UTF-8",
                "--delimiter=-",
                "--header-row",
                "1",
                "--rows",
                "2-5",
                "--",
                "-eleves.csv",
            ]
        );
        assert_eq!(
            csv_params.to_cli_args(Path::new("-eleves.csv"), true),
            vec![
                "--encoding",
                "UTF-8",
                "--delimiter=-",
                "--header-row",
                "1",
                "--rows",
                "2-5",
                "--verbose",
                "--",
                "-eleves.csv",
            ]
        );

        let calc_params = SheetReadParams {
            source: SheetSourceParams::Calc {
                sheet_name: String::from("-v"),
            },
            first_row_is_header: false,
            row_selection: None,
        };
        assert_eq!(
            calc_params.to_cli_args(Path::new("-v"), false),
            vec!["--sheet=-v", "--no-header", "--", "-v"]
        );
        assert_eq!(
            calc_params.to_cli_args(Path::new("-v"), true),
            vec!["--sheet=-v", "--no-header", "--verbose", "--", "-v"]
        );
    }
}
