use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read};
use std::num::NonZeroU32;

use chrono::{NaiveTime, Weekday as ChronoWeekday};
use collomatique_state::InMemoryData;
use collomatique_state_colloscopes::ids::{NewId, SubjectId, TeacherId};
use collomatique_state_colloscopes::slots::Slot;
use collomatique_state_colloscopes::students::Student;
use collomatique_state_colloscopes::subjects::{
    Subject, SubjectInterrogationParameters, SubjectParameters,
};
use collomatique_state_colloscopes::teachers::Teacher;
use collomatique_state_colloscopes::{
    Data, InnerData, NonEmptyRangeInclusive, Op, PersonWithContact,
};
use collomatique_time::{NonZeroMinutes, SlotStart, SlotWithDuration, Weekday, WholeMinuteTime};
use non_empty_string::NonEmptyString;
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BorderSpec {
    pub left: Option<String>,
    pub right: Option<String>,
    pub top: Option<String>,
    pub bottom: Option<String>,
}

#[derive(Debug, Clone)]
pub struct XfSpec {
    pub fill_id: usize,
    pub border_id: usize,
    pub text_rotation: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct Styles {
    pub fills: Vec<Option<String>>,
    pub borders: Vec<BorderSpec>,
    pub cell_xfs: Vec<XfSpec>,
}

#[derive(Debug, Clone)]
pub struct ColSpec {
    pub min: u16,
    pub max: u16,
    pub width: f64,
}

#[derive(Debug, Clone)]
pub struct CellInfo {
    pub value: String,
    pub style_index: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct ParsedSheet {
    pub name: String,
    pub cells: BTreeMap<String, CellInfo>,
    pub merges: Vec<String>,
    pub cols: Vec<ColSpec>,
    styles: Styles,
}

#[derive(Debug, Clone)]
pub struct ParsedWorkbook {
    pub sheets: Vec<ParsedSheet>,
}

impl ParsedWorkbook {
    pub fn sheet(&self, name: &str) -> &ParsedSheet {
        self.sheets
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| {
                let names: Vec<_> = self.sheets.iter().map(|s| s.name.as_str()).collect();
                panic!("sheet '{name}' not found; available sheets: {names:?}")
            })
    }
}

impl ParsedSheet {
    pub fn value(&self, cell_ref: &str) -> Option<&str> {
        self.cells.get(cell_ref).map(|c| c.value.as_str())
    }

    fn xf(&self, cell_ref: &str) -> &XfSpec {
        let cell = self
            .cells
            .get(cell_ref)
            .unwrap_or_else(|| panic!("cell {cell_ref} missing in sheet '{}'", self.name));
        let idx = cell.style_index.unwrap_or_else(|| {
            panic!(
                "cell {cell_ref} has no style index in sheet '{}'",
                self.name
            )
        });
        &self.styles.cell_xfs[idx]
    }

    pub fn fill_rgb(&self, cell_ref: &str) -> Option<&str> {
        let xf = self.xf(cell_ref);
        self.styles.fills.get(xf.fill_id)?.as_deref()
    }

    pub fn border(&self, cell_ref: &str) -> &BorderSpec {
        let xf = self.xf(cell_ref);
        &self.styles.borders[xf.border_id]
    }

    pub fn text_rotation(&self, cell_ref: &str) -> Option<u32> {
        self.xf(cell_ref).text_rotation
    }

    pub fn has_merge(&self, range_ref: &str) -> bool {
        self.merges.iter().any(|m| m == range_ref)
    }

    pub fn col_width(&self, col_0based: u16) -> Option<f64> {
        let col_1based = col_0based + 1;
        self.cols
            .iter()
            .rev()
            .find(|c| c.min <= col_1based && col_1based <= c.max)
            .map(|c| c.width)
    }
}

pub fn build_and_parse(data: &InnerData, config: &crate::Config) -> ParsedWorkbook {
    let mut wb = crate::build_workbook(&data.params, &data.colloscope, config)
        .expect("build_workbook should succeed");
    let bytes = wb.save_to_buffer().expect("save_to_buffer should succeed");
    parse_xlsx_bytes(&bytes)
}

pub fn parse_xlsx_bytes(bytes: &[u8]) -> ParsedWorkbook {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).expect("valid xlsx zip");

    let workbook_xml =
        read_zip_entry(&mut archive, "xl/workbook.xml").expect("xl/workbook.xml must exist");
    let sheet_names = parse_workbook_sheet_names(&workbook_xml);

    let shared_strings = read_zip_entry(&mut archive, "xl/sharedStrings.xml")
        .map(|xml| parse_shared_strings(&xml))
        .unwrap_or_default();

    let styles_xml =
        read_zip_entry(&mut archive, "xl/styles.xml").expect("xl/styles.xml must exist");
    let styles = parse_styles(&styles_xml);

    let mut sheets = Vec::with_capacity(sheet_names.len());
    for (idx, name) in sheet_names.into_iter().enumerate() {
        let path = format!("xl/worksheets/sheet{}.xml", idx + 1);
        let sheet_xml =
            read_zip_entry(&mut archive, &path).unwrap_or_else(|| panic!("{path} must exist"));
        let (cells, merges, cols) = parse_worksheet(&sheet_xml, &shared_strings);
        sheets.push(ParsedSheet {
            name,
            cells,
            merges,
            cols,
            styles: styles.clone(),
        });
    }

    ParsedWorkbook { sheets }
}

fn read_zip_entry(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<String> {
    let mut file = archive.by_name(name).ok()?;
    let mut content = String::new();
    file.read_to_string(&mut content).expect("valid utf-8 xml");
    Some(content)
}

fn attr_value(e: &BytesStart<'_>, key: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == key {
            return attr
                .normalized_value(quick_xml::XmlVersion::default())
                .ok()
                .map(|s| s.into_owned());
        }
    }
    None
}

fn parse_workbook_sheet_names(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut names = Vec::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if e.local_name().as_ref() == b"sheet" =>
            {
                if let Some(name) = attr_value(e, b"name") {
                    names.push(name);
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => panic!("error parsing workbook.xml: {e}"),
            _ => {}
        }
        buf.clear();
    }
    names
}

fn parse_shared_strings(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut strings = Vec::new();
    let mut buf = Vec::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut current = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"si" => {
                    in_si = true;
                    current.clear();
                }
                b"t" if in_si => {
                    in_t = true;
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) => {
                if e.local_name().as_ref() == b"si" {
                    strings.push(String::new());
                }
            }
            Ok(Event::Text(ref e)) if in_si && in_t => {
                current.push_str(&e.decode().expect("utf8"));
            }
            Ok(Event::GeneralRef(ref e)) if in_si && in_t => {
                if let Some(ch) = e.resolve_char_ref().ok().flatten() {
                    current.push(ch);
                } else {
                    match &**e {
                        b"amp" => current.push('&'),
                        b"lt" => current.push('<'),
                        b"gt" => current.push('>'),
                        b"quot" => current.push('"'),
                        b"apos" => current.push('\''),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"t" => in_t = false,
                b"si" => {
                    in_si = false;
                    strings.push(std::mem::take(&mut current));
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => panic!("error parsing sharedStrings.xml: {e}"),
            _ => {}
        }
        buf.clear();
    }
    strings
}

fn parse_styles(xml: &str) -> Styles {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();

    let mut fills: Vec<Option<String>> = Vec::new();
    let mut borders: Vec<BorderSpec> = Vec::new();
    let mut cell_xfs: Vec<XfSpec> = Vec::new();

    let mut in_fills = false;
    let mut in_fill = false;
    let mut current_fill: Option<String> = None;

    let mut in_borders = false;
    let mut in_border = false;
    let mut current_border = BorderSpec::default();

    let mut in_cell_xfs = false;
    let mut in_xf = false;
    let mut current_xf: Option<XfSpec> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"fills" => in_fills = true,
                b"fill" if in_fills => {
                    in_fill = true;
                    current_fill = None;
                }
                b"fgColor" if in_fill => {
                    current_fill = attr_value(e, b"rgb");
                }
                b"borders" => in_borders = true,
                b"border" if in_borders => {
                    in_border = true;
                    current_border = BorderSpec::default();
                }
                b"left" if in_border => current_border.left = attr_value(e, b"style"),
                b"right" if in_border => current_border.right = attr_value(e, b"style"),
                b"top" if in_border => current_border.top = attr_value(e, b"style"),
                b"bottom" if in_border => current_border.bottom = attr_value(e, b"style"),
                b"cellXfs" => in_cell_xfs = true,
                b"xf" if in_cell_xfs => {
                    in_xf = true;
                    current_xf = Some(XfSpec {
                        fill_id: attr_value(e, b"fillId")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0),
                        border_id: attr_value(e, b"borderId")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0),
                        text_rotation: None,
                    });
                }
                b"alignment" if in_xf => {
                    if let Some(xf) = current_xf.as_mut() {
                        xf.text_rotation =
                            attr_value(e, b"textRotation").and_then(|v| v.parse().ok());
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match e.local_name().as_ref() {
                b"fill" if in_fills => fills.push(None),
                b"fgColor" if in_fill => {
                    current_fill = attr_value(e, b"rgb");
                }
                b"border" if in_borders => borders.push(BorderSpec::default()),
                b"left" if in_border => current_border.left = attr_value(e, b"style"),
                b"right" if in_border => current_border.right = attr_value(e, b"style"),
                b"top" if in_border => current_border.top = attr_value(e, b"style"),
                b"bottom" if in_border => current_border.bottom = attr_value(e, b"style"),
                b"xf" if in_cell_xfs => {
                    cell_xfs.push(XfSpec {
                        fill_id: attr_value(e, b"fillId")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0),
                        border_id: attr_value(e, b"borderId")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0),
                        text_rotation: None,
                    });
                }
                b"alignment" if in_xf => {
                    if let Some(xf) = current_xf.as_mut() {
                        xf.text_rotation =
                            attr_value(e, b"textRotation").and_then(|v| v.parse().ok());
                    }
                }
                _ => {}
            },
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"fills" => in_fills = false,
                b"fill" if in_fills => {
                    in_fill = false;
                    fills.push(current_fill.take());
                }
                b"borders" => in_borders = false,
                b"border" if in_borders => {
                    in_border = false;
                    borders.push(std::mem::take(&mut current_border));
                }
                b"cellXfs" => in_cell_xfs = false,
                b"xf" if in_cell_xfs => {
                    in_xf = false;
                    if let Some(xf) = current_xf.take() {
                        cell_xfs.push(xf);
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => panic!("error parsing styles.xml: {e}"),
            _ => {}
        }
        buf.clear();
    }

    Styles {
        fills,
        borders,
        cell_xfs,
    }
}

fn parse_worksheet(
    xml: &str,
    shared_strings: &[String],
) -> (BTreeMap<String, CellInfo>, Vec<String>, Vec<ColSpec>) {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();

    let mut cells: BTreeMap<String, CellInfo> = BTreeMap::new();
    let mut merges: Vec<String> = Vec::new();
    let mut cols: Vec<ColSpec> = Vec::new();

    let mut current_ref: Option<String> = None;
    let mut current_type: Option<String> = None;
    let mut current_style: Option<usize> = None;
    let mut current_raw = String::new();
    let mut in_v = false;
    let mut in_t = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.local_name().as_ref() {
                b"c" => {
                    current_ref = attr_value(e, b"r");
                    current_type = attr_value(e, b"t");
                    current_style = attr_value(e, b"s").and_then(|v| v.parse().ok());
                    current_raw.clear();
                }
                b"v" if current_ref.is_some() => in_v = true,
                b"t" if current_ref.is_some() => in_t = true,
                b"col" => {
                    if let (Some(min), Some(max), Some(width)) = (
                        attr_value(e, b"min").and_then(|v| v.parse().ok()),
                        attr_value(e, b"max").and_then(|v| v.parse().ok()),
                        attr_value(e, b"width").and_then(|v| v.parse().ok()),
                    ) {
                        cols.push(ColSpec { min, max, width });
                    }
                }
                b"mergeCell" => {
                    if let Some(r) = attr_value(e, b"ref") {
                        merges.push(r);
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match e.local_name().as_ref() {
                b"c" => {
                    if let Some(r) = attr_value(e, b"r") {
                        let style_index = attr_value(e, b"s").and_then(|v| v.parse().ok());
                        cells.insert(
                            r,
                            CellInfo {
                                value: String::new(),
                                style_index,
                            },
                        );
                    }
                }
                b"col" => {
                    if let (Some(min), Some(max), Some(width)) = (
                        attr_value(e, b"min").and_then(|v| v.parse().ok()),
                        attr_value(e, b"max").and_then(|v| v.parse().ok()),
                        attr_value(e, b"width").and_then(|v| v.parse().ok()),
                    ) {
                        cols.push(ColSpec { min, max, width });
                    }
                }
                b"mergeCell" => {
                    if let Some(r) = attr_value(e, b"ref") {
                        merges.push(r);
                    }
                }
                _ => {}
            },
            Ok(Event::Text(ref e)) if in_v || in_t => {
                current_raw.push_str(&e.decode().expect("utf8"));
            }
            Ok(Event::GeneralRef(ref e)) if in_v || in_t => {
                if let Some(ch) = e.resolve_char_ref().ok().flatten() {
                    current_raw.push(ch);
                } else {
                    match &**e {
                        b"amp" => current_raw.push('&'),
                        b"lt" => current_raw.push('<'),
                        b"gt" => current_raw.push('>'),
                        b"quot" => current_raw.push('"'),
                        b"apos" => current_raw.push('\''),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) => match e.local_name().as_ref() {
                b"v" => in_v = false,
                b"t" => in_t = false,
                b"c" => {
                    if let Some(r) = current_ref.take() {
                        let value = if current_type.as_deref() == Some("s") {
                            let idx: usize = current_raw
                                .parse()
                                .expect("shared string index must be usize");
                            shared_strings[idx].clone()
                        } else {
                            std::mem::take(&mut current_raw)
                        };
                        cells.insert(
                            r,
                            CellInfo {
                                value,
                                style_index: current_style.take(),
                            },
                        );
                    }
                    current_type = None;
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(e) => panic!("error parsing worksheet xml: {e}"),
            _ => {}
        }
        buf.clear();
    }

    (cells, merges, cols)
}

pub fn apply(data: &mut Data, op: Op) -> Option<NewId> {
    let (annotated, new_id) = data.annotate(op);
    data.apply(&annotated)
        .unwrap_or_else(|e| panic!("test setup op failed: {e}"));
    new_id
}

pub fn slot_start(day: ChronoWeekday, hour: u32, min: u32) -> SlotStart {
    SlotStart {
        weekday: Weekday(day),
        start_time: WholeMinuteTime::new(NaiveTime::from_hms_opt(hour, min, 0).unwrap()).unwrap(),
    }
}

pub fn slot_window(
    day: ChronoWeekday,
    hour: u32,
    min: u32,
    duration_mins: u32,
) -> SlotWithDuration {
    SlotWithDuration::new(
        slot_start(day, hour, min),
        NonZeroMinutes::new(duration_mins).unwrap(),
    )
    .unwrap()
}

pub fn make_subject(name: &str, max_groups_per_interrog: u32) -> Subject {
    Subject {
        parameters: SubjectParameters {
            name: name.to_string(),
            interrogation_parameters: Some(SubjectInterrogationParameters {
                groups_per_interrogation: NonEmptyRangeInclusive::new(
                    NonZeroU32::new(1).unwrap()..=NonZeroU32::new(max_groups_per_interrog).unwrap(),
                )
                .unwrap(),
                duration: NonZeroMinutes::new(60).unwrap(),
                ..Default::default()
            }),
        },
        excluded_periods: BTreeSet::new(),
        week_pattern: None,
    }
}

pub fn make_teacher(
    surname: &str,
    firstname: &str,
    email: Option<&str>,
    tel: Option<&str>,
    subjects: impl IntoIterator<Item = SubjectId>,
) -> Teacher {
    Teacher {
        desc: PersonWithContact {
            surname: surname.to_string(),
            firstname: firstname.to_string(),
            tel: tel.and_then(|s| NonEmptyString::new(s.to_string()).ok()),
            email: email.and_then(|s| NonEmptyString::new(s.to_string()).ok()),
        },
        subjects: subjects.into_iter().collect(),
    }
}

pub fn make_student(
    surname: &str,
    firstname: &str,
    email: Option<&str>,
    tel: Option<&str>,
) -> Student {
    Student {
        desc: PersonWithContact {
            surname: surname.to_string(),
            firstname: firstname.to_string(),
            tel: tel.and_then(|s| NonEmptyString::new(s.to_string()).ok()),
            email: email.and_then(|s| NonEmptyString::new(s.to_string()).ok()),
        },
        excluded_periods: BTreeSet::new(),
    }
}

pub fn make_slot(
    subject_id: SubjectId,
    teacher_id: TeacherId,
    day: ChronoWeekday,
    hour: u32,
    min: u32,
    extra_info: &str,
) -> Slot {
    Slot {
        subject_id,
        teacher_id,
        start_time: slot_start(day, hour, min),
        extra_info: extra_info.to_string(),
        week_pattern: None,
        cost: 0,
    }
}
