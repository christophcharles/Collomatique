use super::*;
use crate::NonEmptyRangeInclusive;
use crate::ids::Id;
use crate::subjects::{SubjectInterrogationParameters, SubjectParameters};
use std::num::NonZeroU32;

fn subject_with_groups(min: u32, max: u32) -> Subject {
    Subject {
        parameters: SubjectParameters {
            name: "Physique".into(),
            interrogation_parameters: Some(SubjectInterrogationParameters {
                groups_per_interrogation: NonEmptyRangeInclusive::new(
                    NonZeroU32::new(min).unwrap()..=NonZeroU32::new(max).unwrap(),
                )
                .expect("non-empty range"),
                ..Default::default()
            }),
        },
        ..Default::default()
    }
}

#[test]
fn default_is_vertical_only_when_several_groups_are_allowed() {
    assert_eq!(
        TextOrientation::default_for_subject(&subject_with_groups(1, 1)),
        TextOrientation::Horizontal
    );
    assert_eq!(
        TextOrientation::default_for_subject(&subject_with_groups(1, 2)),
        TextOrientation::Vertical
    );
    assert_eq!(
        TextOrientation::default_for_subject(&subject_with_groups(2, 3)),
        TextOrientation::Vertical
    );

    let no_interrogations = Subject {
        parameters: SubjectParameters {
            name: "Sport".into(),
            interrogation_parameters: None,
        },
        ..Default::default()
    };
    assert_eq!(
        TextOrientation::default_for_subject(&no_interrogations),
        TextOrientation::Horizontal
    );
}

#[test]
fn resolved_prefers_the_forced_value() {
    let several = subject_with_groups(1, 3);
    let single = subject_with_groups(1, 1);
    let forced_horizontal = unsafe { SlotId::new(1) };
    let forced_vertical = unsafe { SlotId::new(2) };
    let free = unsafe { SlotId::new(3) };

    let mut orientations = ExportOrientations::default();
    orientations
        .slots
        .insert(forced_horizontal, TextOrientation::Horizontal);
    orientations
        .slots
        .insert(forced_vertical, TextOrientation::Vertical);

    assert_eq!(
        orientations.resolved(forced_horizontal, &several),
        TextOrientation::Horizontal
    );
    assert_eq!(
        orientations.resolved(forced_vertical, &single),
        TextOrientation::Vertical
    );
    assert_eq!(orientations.forced(free), None);
    assert_eq!(
        orientations.resolved(free, &several),
        TextOrientation::Vertical
    );
    assert_eq!(
        orientations.resolved(free, &single),
        TextOrientation::Horizontal
    );
}
