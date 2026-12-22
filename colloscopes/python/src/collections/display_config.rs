//! The visual display configuration of a document
//!
//! Reached as `doc.display_config`: the presentation settings shared by the
//! colloscope grid and the XLSX export — the color palette, sparse per-week
//! background color overrides, and sparse per-slot text orientation overrides.
//!
//! Like [ExportConfig], the view is bound to the document alone and reads the
//! current state on every access, so nothing here can go stale. The two sparse
//! override tables name entities (`Week` and `Slot`): arguments follow the
//! handle-or-id convention ([crate::handles::argument]), so a dead week or slot
//! raises `StaleHandleError` before any op is built, and deleting a week or
//! slot cascades to clear its override.
//!
//! [ExportConfig]: crate::collections::ExportConfig

use pyo3::prelude::*;
use pyo3::types::{PyAny, PyDict};

use collomatique_ops::{DisplayConfigContents, DisplayConfigUpdateOp, UpdateOp};
use collomatique_state_colloscopes::InnerData;
use collomatique_state_colloscopes::display_config::DisplayPalette as RawDisplayPalette;

use crate::Document;
use crate::collections::{Slot, Week};
use crate::data::Value as _;
use crate::data::{DisplayConfigData, DisplayPaletteData};
use crate::handles::{Handle as _, argument};
use crate::results::OpResult;
use crate::values::{Color, TextOrientation};

/// The visual display configuration of one document
///
/// Frozen and holding nothing but the document: it is a view, so two of them
/// on the same document are interchangeable and neither can go stale.
#[pyclass(module = "collomatique", frozen)]
pub struct DisplayConfig {
    doc: Py<Document>,
}

impl DisplayConfig {
    /// Builds the view — `doc.display_config` is the only way to get one
    pub(crate) fn new(doc: Py<Document>) -> DisplayConfig {
        DisplayConfig { doc }
    }

    /// Reads the document behind the view
    fn with_data<R>(&self, py: Python<'_>, f: impl FnOnce(&InnerData) -> R) -> R {
        let doc = self.doc.borrow(py);
        f(doc.data().get_inner_data())
    }

    /// Writes through the document the view came from
    fn write(&self, py: Python<'_>, op: UpdateOp) -> PyResult<OpResult> {
        let mut doc = self.doc.borrow_mut(py);
        doc.update(py, op)
    }
}

#[pymethods]
impl DisplayConfig {
    /// The shared color palette
    #[getter]
    fn palette(&self, py: Python<'_>) -> DisplayPalette {
        DisplayPalette::mint(self.doc.clone_ref(py))
    }

    /// The forced per-week background colors, as a read-only mapping of
    /// [Week] to [Color]
    ///
    /// A `types.MappingProxyType` over a fresh dict: reading it is reading the
    /// document, mutating it is `TypeError`.
    #[getter]
    fn week_colors<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let entries: Vec<_> = self.with_data(py, |data| {
            data.display_config
                .week_colors
                .iter()
                .map(|(week_id, color)| (week_id, *color))
                .collect()
        });
        let dict = PyDict::new(py);
        for (week_id, color) in entries {
            dict.set_item(
                Week::mint(self.doc.clone_ref(py), week_id),
                Color::from_model(&color),
            )?;
        }
        py.import("types")?
            .getattr("MappingProxyType")?
            .call1((dict,))
    }

    /// The forced per-slot text orientations, as a read-only mapping of
    /// [Slot] to [TextOrientation]
    ///
    /// A `types.MappingProxyType` over a fresh dict: reading it is reading the
    /// document, mutating it is `TypeError`.
    #[getter]
    fn slot_orientations<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let entries: Vec<_> = self.with_data(py, |data| {
            data.display_config
                .slot_orientations
                .iter()
                .map(|(slot_id, orientation)| (slot_id, *orientation))
                .collect()
        });
        let dict = PyDict::new(py);
        for (slot_id, orientation) in entries {
            dict.set_item(
                Slot::mint(self.doc.clone_ref(py), slot_id),
                TextOrientation::from_model(orientation),
            )?;
        }
        py.import("types")?
            .getattr("MappingProxyType")?
            .call1((dict,))
    }

    /// The resolved special background color of a week, or `None` for the
    /// row's default background / stripes
    ///
    /// Applies the model's priority order:
    /// 1. Explicit forced color (`week_colors[week]`)
    /// 2. Week without interrogations (`no_interrogation_color`)
    /// 3. Annotated week when `annotation_color_enabled` is true (`annotation_color`)
    /// 4. `None` (default background / alternating stripes)
    ///
    /// Takes a [Week] handle or a [WeekId]; one this document does not hold
    /// raises `StaleHandleError`.
    ///
    /// [WeekId]: crate::ids::WeekId
    fn color_for(&self, py: Python<'_>, week: &Bound<'_, PyAny>) -> PyResult<Option<Color>> {
        let week_id = argument::<Week>(&self.doc, week)?;
        Ok(self.with_data(py, |data| {
            if let Some(color) = data.display_config.forced_week_color(week_id) {
                return Some(Color::from_model(&color));
            }
            let week = data
                .params
                .weeks
                .find_week(week_id)
                .expect("a live week should be found");
            if !week.interrogations {
                return Some(Color::from_model(
                    &data.display_config.palette.no_interrogation_color,
                ));
            }
            if week.annotation.is_some() && data.display_config.palette.annotation_color_enabled {
                return Some(Color::from_model(
                    &data.display_config.palette.annotation_color,
                ));
            }
            None
        }))
    }

    /// The explicitly forced background color of a week, or `None`
    ///
    /// Takes a [Week] handle or a [WeekId]; one this document does not hold
    /// raises `StaleHandleError`.
    ///
    /// [WeekId]: crate::ids::WeekId
    fn forced_week_color(
        &self,
        py: Python<'_>,
        week: &Bound<'_, PyAny>,
    ) -> PyResult<Option<Color>> {
        let week_id = argument::<Week>(&self.doc, week)?;
        Ok(self.with_data(py, |data| {
            data.display_config
                .forced_week_color(week_id)
                .map(|color| Color::from_model(&color))
        }))
    }

    /// The text orientation of one slot's cells in the colloscope grid and export
    ///
    /// The resolved value: the orientation forced for the slot when there is
    /// one, the default of its subject otherwise — vertical when the subject
    /// allows several groups per colle, horizontal when it does not.
    ///
    /// Takes a [Slot] handle or a [SlotId]; one this document does not hold
    /// raises `StaleHandleError`.
    ///
    /// [SlotId]: crate::ids::SlotId
    fn orientation_for(
        &self,
        py: Python<'_>,
        slot: &Bound<'_, PyAny>,
    ) -> PyResult<TextOrientation> {
        let slot_id = argument::<Slot>(&self.doc, slot)?;
        Ok(self.with_data(py, |data| {
            let (subject_id, _) = data
                .params
                .slots
                .find_slot_with_subject(slot_id)
                .expect("a live slot should be found");
            let subject = data
                .params
                .subjects
                .find_subject(subject_id)
                .expect("a live slot's subject should be found");
            TextOrientation::from_model(
                data.display_config
                    .resolved_slot_orientation(slot_id, subject),
            )
        }))
    }

    /// The explicitly forced text orientation of a slot, or `None`
    ///
    /// Takes a [Slot] handle or a [SlotId]; one this document does not hold
    /// raises `StaleHandleError`.
    ///
    /// [SlotId]: crate::ids::SlotId
    fn forced_slot_orientation(
        &self,
        py: Python<'_>,
        slot: &Bound<'_, PyAny>,
    ) -> PyResult<Option<TextOrientation>> {
        let slot_id = argument::<Slot>(&self.doc, slot)?;
        Ok(self.with_data(py, |data| {
            data.display_config
                .forced_slot_orientation(slot_id)
                .map(TextOrientation::from_model)
        }))
    }

    /// The whole display configuration, detached — a `DisplayConfigData`
    /// holding the palette and both override maps
    fn to_data<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let contents = self.with_data(py, |data| DisplayConfigContents::from(&data.display_config));
        DisplayConfigData::to_py(py, &contents)
    }

    /// Rewrites the shared color palette whole
    fn set_palette(&self, py: Python<'_>, data: &Bound<'_, PyAny>) -> PyResult<OpResult> {
        let palette = DisplayPaletteData::from_py(&self.doc, data)?;

        self.write(
            py,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::UpdatePalette(palette)),
        )
    }

    /// Forces the background color of a week, or resets it to default (`None`)
    fn set_week_color(
        &self,
        py: Python<'_>,
        week: &Bound<'_, PyAny>,
        color: Option<Color>,
    ) -> PyResult<OpResult> {
        let week_id = argument::<Week>(&self.doc, week)?;
        let raw_color = color.map(|c| c.to_model());

        self.write(
            py,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetWeekColor(week_id, raw_color)),
        )
    }

    /// Forces the text orientation of a slot, or resets it to default (`None`)
    fn set_slot_orientation(
        &self,
        py: Python<'_>,
        slot: &Bound<'_, PyAny>,
        orientation: Option<TextOrientation>,
    ) -> PyResult<OpResult> {
        let slot_id = argument::<Slot>(&self.doc, slot)?;
        let raw_orientation = orientation.map(TextOrientation::to_model);

        self.write(
            py,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::SetSlotOrientation(
                slot_id,
                raw_orientation,
            )),
        )
    }

    /// Rewrites the whole display configuration (palette and both override
    /// maps) in one history entry
    fn set(&self, py: Python<'_>, data: &Bound<'_, PyAny>) -> PyResult<OpResult> {
        let contents = DisplayConfigData::from_py(&self.doc, data)?;

        self.write(
            py,
            UpdateOp::DisplayConfig(DisplayConfigUpdateOp::UpdateDisplayConfig(contents)),
        )
    }

    fn __repr__(&self) -> String {
        "<collomatique.DisplayConfig>".to_owned()
    }
}

/// The color palette shared by the colloscope grid and the XLSX export
///
/// A live sub-view bound to `(document,)` alone: it reads the current state on
/// every access and nothing can go stale.
#[pyclass(module = "collomatique", frozen)]
pub struct DisplayPalette {
    doc: Py<Document>,
}

impl DisplayPalette {
    /// Builds the view — `doc.display_config.palette` is the only way to get one
    pub(crate) fn mint(doc: Py<Document>) -> DisplayPalette {
        DisplayPalette { doc }
    }

    /// Reads the palette behind the view
    fn read<R>(&self, py: Python<'_>, f: impl FnOnce(&RawDisplayPalette) -> R) -> R {
        let doc = self.doc.borrow(py);
        f(&doc.data().get_inner_data().display_config.palette)
    }
}

#[pymethods]
impl DisplayPalette {
    /// The base background color of the grid and sheets
    #[getter]
    fn background_color(&self, py: Python<'_>) -> Color {
        self.read(py, |palette| Color::from_model(&palette.background_color))
    }

    /// Whether alternating stripes are drawn
    #[getter]
    fn stripes_color_enabled(&self, py: Python<'_>) -> bool {
        self.read(py, |palette| palette.stripes_color_enabled)
    }

    /// The color of the alternating stripes
    #[getter]
    fn stripes_color(&self, py: Python<'_>) -> Color {
        self.read(py, |palette| Color::from_model(&palette.stripes_color))
    }

    /// The color of a week that holds no interrogations
    #[getter]
    fn no_interrogation_color(&self, py: Python<'_>) -> Color {
        self.read(py, |palette| {
            Color::from_model(&palette.no_interrogation_color)
        })
    }

    /// Whether annotated weeks are tinted
    #[getter]
    fn annotation_color_enabled(&self, py: Python<'_>) -> bool {
        self.read(py, |palette| palette.annotation_color_enabled)
    }

    /// The tint of annotated weeks
    #[getter]
    fn annotation_color(&self, py: Python<'_>) -> Color {
        self.read(py, |palette| Color::from_model(&palette.annotation_color))
    }

    /// Whether cells violating an incompatibility are highlighted
    #[getter]
    fn incompat_violation_color_enabled(&self, py: Python<'_>) -> bool {
        self.read(py, |palette| palette.incompat_violation_color_enabled)
    }

    /// The highlight color of cells violating an incompatibility
    #[getter]
    fn incompat_violation_color(&self, py: Python<'_>) -> Color {
        self.read(py, |palette| {
            Color::from_model(&palette.incompat_violation_color)
        })
    }

    /// This palette, detached — a `DisplayPaletteData` holding what the view shows
    fn to_data<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let palette = self.read(py, |palette| palette.clone());
        DisplayPaletteData::to_py(py, &palette)
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        match other.cast::<DisplayPalette>() {
            Ok(other) => std::ptr::eq(self.doc.as_ptr(), other.get().doc.as_ptr()),
            Err(_) => false,
        }
    }

    fn __hash__(&self) -> u64 {
        use std::hash::{Hash, Hasher};

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (self.doc.as_ptr() as usize).hash(&mut hasher);
        hasher.finish()
    }

    fn __repr__(&self) -> String {
        "<collomatique.DisplayPalette>".to_owned()
    }
}
