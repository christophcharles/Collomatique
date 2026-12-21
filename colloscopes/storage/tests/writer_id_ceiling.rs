//! The writer's id-ceiling check (spec §3)
//!
//! Ids are capped at 2^63 - 1 by the file format, not by the in-memory
//! model: the id issuer hands out numbers without an upper bound. So a
//! perfectly valid document can hold an id the format cannot express,
//! and the writer has to say so instead of writing a file no reader
//! would accept.

use collomatique_state::{AppState, traits::Manager};
use collomatique_state_colloscopes::{
    Data, DisplayConfigOp, NewId, Op, SlotOp, StudentOp, TextOrientation, WeekOp,
    display_config::Color, slots::Slot, students::Student, weeks::WeekDesc,
};
use collomatique_storage::*;

/// Runs the in-memory invariant gate on a decoded document
///
/// The decoder returns a raw [InnerData](collomatique_state_colloscopes::InnerData)
/// and diagnoses every constraint of the file format itself, so this is
/// expected to always succeed — holding it to that is exactly why the
/// tests below call it.
fn gate(inner: collomatique_state_colloscopes::InnerData) -> Data {
    Data::from_inner_data(inner).expect("decoded documents must pass the invariant gate")
}

fn document(entries: &[String]) -> String {
    format!(
        r#"{{
    "header": {{
        "file_type": "Collomatique",
        "produced_with_version": "0.1.0-alpha.0.99",
        "file_content": "Colloscope"
    }},
    "entries": [{}]
}}"#,
        entries.join(",\n")
    )
}

fn entry(content: &str) -> String {
    format!(
        r#"{{ "minimum_spec_version": 2, "needed_entry": true, "content": {} }}"#,
        content
    )
}

/// A document whose only entity is a student carrying the very last
/// legal id
fn document_at_the_ceiling() -> String {
    document(&[entry(&format!(
        r#"{{ "Students": [
            {{ "id": {}, "surname": "Potter", "firstname": "Harry", "tel": null, "email": null, "excluded_periods": [] }}
        ] }}"#,
        u64::MAX >> 1
    ))])
}

#[test]
fn a_document_at_the_ceiling_is_written_back() {
    // 2^63 - 1 is a legal id, so this document is writable — and its
    // file is the same one it came from. This is the writer-side twin of
    // the decoder's `object_id_exactly_at_the_ceiling_is_accepted`.
    let content = document_at_the_ceiling();
    let (inner, caveats) = deserialize_data(&content).expect("A boundary document should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);

    let serialized = serialize_data(data.get_inner_data())
        .expect("A document at the ceiling should be writable");
    assert!(serialized.contains(&(u64::MAX >> 1).to_string()));

    let (decoded, _caveats) =
        deserialize_data(&serialized).expect("The written document should decode");
    assert_eq!(gate(decoded), data);
}

#[test]
fn one_edit_past_the_ceiling_makes_the_document_unwritable() {
    // The id issuer resumes just above the largest id of the file, and
    // has no upper bound of its own: the very next entity created here
    // gets 2^63, one past what the format can hold. Before this check
    // the writer produced that file silently, and no reader would take
    // it back.
    let content = document_at_the_ceiling();
    let (inner, _caveats) = deserialize_data(&content).expect("A boundary document should decode");

    let mut state = AppState::<_, String>::new(gate(inner));
    let result = state.apply(
        Op::Student(StudentOp::Add(Student::default())),
        "Add one student past the ceiling".to_string(),
    );
    assert!(matches!(result, Ok(Some(NewId::StudentId(_)))));

    assert_eq!(
        serialize_data(state.get_data().get_inner_data()),
        Err(EncodeError::IdAboveCeiling { id: 1 << 63 })
    );
}

#[test]
fn check_encodable_agrees_with_the_writer_on_both_sides_of_the_ceiling() {
    // check_encodable exists so an interface can ask "would this save
    // fail?" without writing anything. It is only useful if it answers
    // exactly what serialize_data would — including the error value — so
    // this pins the two against each other on both sides of the ceiling.
    let content = document_at_the_ceiling();
    let (inner, _caveats) = deserialize_data(&content).expect("A boundary document should decode");

    let mut state = AppState::<_, String>::new(gate(inner));
    assert_eq!(check_encodable(state.get_data().get_inner_data()), Ok(()));
    assert!(serialize_data(state.get_data().get_inner_data()).is_ok());

    let result = state.apply(
        Op::Student(StudentOp::Add(Student::default())),
        "Add one student past the ceiling".to_string(),
    );
    assert!(matches!(result, Ok(Some(NewId::StudentId(_)))));

    assert_eq!(
        check_encodable(state.get_data().get_inner_data()),
        Err(EncodeError::IdAboveCeiling { id: 1 << 63 })
    );
    assert_eq!(
        serialize_data(state.get_data().get_inner_data()),
        Err(EncodeError::IdAboveCeiling { id: 1 << 63 })
    );
}

#[test]
fn a_document_past_the_ceiling_is_rescued_by_compacting() {
    // The same unwritable document as above, and the way out of it. The
    // writer never renumbers on its own; compacting is a decision about
    // the document, taken by whoever owns it, and it always suffices:
    // renumbered densely, these two entities need the ids 0 and 1.
    let content = document_at_the_ceiling();
    let (inner, _caveats) = deserialize_data(&content).expect("A boundary document should decode");

    let mut state = AppState::<_, String>::new(gate(inner));
    let result = state.apply(
        Op::Student(StudentOp::Add(Student::default())),
        "Add one student past the ceiling".to_string(),
    );
    assert!(matches!(result, Ok(Some(NewId::StudentId(_)))));
    assert_eq!(
        serialize_data(state.get_data().get_inner_data()),
        Err(EncodeError::IdAboveCeiling { id: 1 << 63 })
    );

    let compacted = state.get_data().get_inner_data().clone().compact_ids();
    let rescued = serialize_data(&compacted).expect("Compacted ids fit the format");

    // The rescued file is an ordinary document: it reloads cleanly and
    // reserializes identically, with no special handling anywhere. The
    // gate call also proves the compacted document is still valid.
    let (reloaded, caveats) = deserialize_data(&rescued).expect("The rescued file should decode");
    assert!(caveats.is_empty());
    let reloaded = gate(reloaded);
    assert_eq!(
        serialize_data(reloaded.get_inner_data()).expect("Writable again"),
        rescued
    );
}

/// Loads `tests/fixtures/near_ceiling_hogwarts.collomatique`
///
/// That file is `examples/hogwarts.collomatique` with one student — the
/// one who held its largest id — moved to the last id the format allows.
/// It exists so the interface's near-ceiling path can be exercised by
/// hand: it opens like any other document, and the first entity created
/// in it gets an id the file format cannot hold.
///
/// Nothing stops it from being resaved by the application one day, which
/// would renumber it and quietly turn it into an ordinary document. The
/// two tests below are what would notice.
fn load_near_ceiling_fixture() -> Data {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/near_ceiling_hogwarts.collomatique");
    let content = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let (inner, caveats) = deserialize_data(&content).expect("The fixture should decode");
    assert!(caveats.is_empty(), "The fixture should load pristine");
    gate(inner)
}

#[test]
fn the_near_ceiling_fixture_is_writable_as_it_stands() {
    // At the ceiling, not past it: the file is an ordinary document that
    // opens and saves like any other. Only the *next* id is a problem.
    let data = load_near_ceiling_fixture();

    assert_eq!(check_encodable(data.get_inner_data()), Ok(()));
    assert!(serialize_data(data.get_inner_data()).is_ok());
}

#[test]
fn one_edit_on_the_near_ceiling_fixture_passes_the_ceiling() {
    // This is the file's whole purpose, and the exact id in the error is
    // what pins it: the issuer resumes just above the document's largest
    // id, so a first new entity numbered 2^63 proves the largest id in
    // the file is exactly 2^63 - 1. A renumbered fixture would fail here
    // rather than silently stop exercising anything.
    let mut state = AppState::<_, String>::new(load_near_ceiling_fixture());
    let result = state.apply(
        Op::Student(StudentOp::Add(Student::default())),
        "Add one student past the ceiling".to_string(),
    );
    assert!(matches!(result, Ok(Some(NewId::StudentId(_)))));

    assert_eq!(
        check_encodable(state.get_data().get_inner_data()),
        Err(EncodeError::IdAboveCeiling { id: 1 << 63 })
    );
}

#[test]
fn display_config_week_and_slot_ids_respect_the_ceiling_and_compact_cleanly() {
    // A document with one period (id 1), one week at the ceiling - 1, one
    // subject (id 2), one teacher (id 3), and one slot exactly at the ceiling,
    // both referenced by `DisplayConfig`.
    let ceiling = u64::MAX >> 1;
    let week_at_ceiling_minus_one = ceiling - 1;
    let content = document(&[
        entry(&format!(
            r#"{{ "GeneralPlanning": {{
                "first_week": null,
                "periods": [
                    {{ "id": 1, "weeks": [
                        {{ "id": {week_at_ceiling_minus_one}, "interrogations": true, "annotation": null }}
                    ] }}
                ]
            }} }}"#
        )),
        entry(
            r#"{ "Subjects": [
                {
                    "id": 2,
                    "name": "Mathématiques",
                    "interrogation_parameters": {
                        "students_per_group": { "min": 1, "max": 2 },
                        "groups_per_interrogation": { "min": 1, "max": 1 },
                        "duration_minutes": 60,
                        "take_duration_into_account": true,
                        "periodicity": { "ExactlyPeriodic": { "periodicity_in_weeks": 2 } }
                    },
                    "excluded_periods": []
                }
            ] }"#,
        ),
        entry(
            r#"{ "Teachers": [
                { "id": 3, "surname": "Rogue", "firstname": "Severus", "tel": null, "email": null, "subjects": [2] }
            ] }"#,
        ),
        entry(&format!(
            r#"{{ "Slots": [
                {{ "subject_id": 2, "slots": [
                    {{ "id": {ceiling}, "teacher_id": 3, "start": {{ "day": "monday", "time": "14:00" }}, "extra_info": "", "week_pattern_id": null, "cost": 0 }}
                ] }}
            ] }}"#
        )),
        format!(
            r#"{{ "minimum_spec_version": 3, "needed_entry": false, "content": {{ "DisplayConfig": {{
                "background_color": {{ "red": 255, "green": 255, "blue": 255 }},
                "stripes_color_enabled": true,
                "stripes_color": {{ "red": 220, "green": 220, "blue": 230 }},
                "no_interrogation_color": {{ "red": 140, "green": 140, "blue": 140 }},
                "annotation_color_enabled": true,
                "annotation_color": {{ "red": 255, "green": 255, "blue": 0 }},
                "incompat_violation_color_enabled": true,
                "incompat_violation_color": {{ "red": 255, "green": 140, "blue": 105 }},
                "week_colors": [ {{ "week_id": {week_at_ceiling_minus_one}, "color": {{ "red": 10, "green": 20, "blue": 30 }} }} ],
                "slot_orientations": [ {{ "slot_id": {ceiling}, "orientation": "Vertical" }} ]
            }} }} }}"#
        ),
    ]);

    let (inner, caveats) = deserialize_data(&content).expect("Ceiling DisplayConfig should decode");
    assert!(caveats.is_empty());
    let data = gate(inner);
    assert_eq!(check_encodable(data.get_inner_data()), Ok(()));
    assert!(serialize_data(data.get_inner_data()).is_ok());

    // Adding one week and one slot past the ceiling and referencing both in
    // `DisplayConfig` makes the document unwritable until compacted.
    let mut state = AppState::<_, String>::new(data);
    let period_id = state
        .get_data()
        .get_inner_data()
        .params
        .periods
        .period_ids()
        .next()
        .unwrap();
    let subject_id = state
        .get_data()
        .get_inner_data()
        .params
        .subjects
        .ordered_subject_list
        .keys()
        .next()
        .unwrap();
    let teacher_id = state
        .get_data()
        .get_inner_data()
        .params
        .teachers
        .teacher_map
        .keys()
        .next()
        .unwrap();

    let Some(NewId::WeekId(new_week_id)) = state
        .apply(
            Op::Week(WeekOp::AddFront(period_id, WeekDesc::new(true))),
            "Add week past ceiling".to_string(),
        )
        .expect("AddWeek should succeed")
    else {
        panic!("Expected WeekId");
    };
    state
        .apply(
            Op::DisplayConfig(DisplayConfigOp::SetWeekColor(
                new_week_id,
                Some(Color {
                    red: 1,
                    green: 2,
                    blue: 3,
                }),
            )),
            "Set color on new week".to_string(),
        )
        .expect("SetWeekColor should succeed");

    let Some(NewId::SlotId(new_slot_id)) = state
        .apply(
            Op::Slot(SlotOp::AddAfter(
                None,
                Slot {
                    subject_id,
                    teacher_id,
                    start_time: collomatique_time::SlotStart {
                        weekday: collomatique_time::Weekday(chrono::Weekday::Tue),
                        start_time: collomatique_time::WholeMinuteTime::new(
                            chrono::NaiveTime::from_hms_opt(15, 0, 0).unwrap(),
                        )
                        .unwrap(),
                    },
                    extra_info: String::new(),
                    week_pattern: None,
                    cost: 0,
                },
            )),
            "Add slot past ceiling".to_string(),
        )
        .expect("AddSlot should succeed")
    else {
        panic!("Expected SlotId");
    };
    state
        .apply(
            Op::DisplayConfig(DisplayConfigOp::SetSlotOrientation(
                new_slot_id,
                Some(TextOrientation::Horizontal),
            )),
            "Set orientation on new slot".to_string(),
        )
        .expect("SetSlotOrientation should succeed");

    assert_eq!(
        check_encodable(state.get_data().get_inner_data()),
        Err(EncodeError::IdAboveCeiling { id: 1 << 63 })
    );
    assert_eq!(
        serialize_data(state.get_data().get_inner_data()),
        Err(EncodeError::IdAboveCeiling { id: 1 << 63 })
    );

    // Compacting remaps DisplayConfig's week_colors and slot_orientations too.
    let compacted = state.get_data().get_inner_data().clone().compact_ids();
    let rescued = serialize_data(&compacted).expect("Compacted DisplayConfig should be writable");
    let (reloaded, caveats) = deserialize_data(&rescued).expect("Rescued file should decode");
    assert!(caveats.is_empty());
    let reloaded = gate(reloaded);
    assert_eq!(
        reloaded.get_inner_data().display_config.week_colors.len(),
        2
    );
    assert_eq!(
        reloaded
            .get_inner_data()
            .display_config
            .slot_orientations
            .len(),
        2
    );
}
