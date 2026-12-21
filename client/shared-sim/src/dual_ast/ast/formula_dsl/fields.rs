//! Known `edit_field_id` name ↔ ID mapping and type/channel validation for Formula DSL (s-911).
//!
//! Guarantees:
//! - Deterministic bidirectional mapping between canonical `edit_field_id` names and `u32` IDs.
//! - Infers read/write [`FormulaValueType`] from component-scoped [`ALL_COMPONENT_SPECS`]
//!   (excluding node-only fields like `NODE_ACTIVE` / `POS_X`) and [`FormulaFieldChannel`]
//!   consistent with `kernel::formula_registry`.
//! - Rejects unknown field IDs and self-rewrites into `Logic` / `FormulaRoot` / `FormulaNode`
//!   fields fail-closed.
//!
//! Non-guarantees:
//! - Runtime component existence or component-kind matching (validated at host eval time).

#![forbid(unsafe_code)]

use alchemy_protocol::{edit_field_id, is_formula_field_id, is_logic_field_id, known_field_id};

use super::super::formula_types::{FormulaFieldChannel, FormulaValueType};
use super::error::{FormulaDslError, FormulaDslErrorKind, FormulaDslSpan};
use super::syntax::ParsedFieldSpec;
use crate::scene_store::{FieldSpec, FieldValueKind, ALL_COMPONENT_SPECS};

/// Look up a component-scoped [`FieldSpec`] (excludes node-only fields like `NODE_ACTIVE`/`POS_X`).
fn lookup_component_field_spec(field_id: u32) -> Option<&'static FieldSpec> {
    ALL_COMPONENT_SPECS
        .iter()
        .find_map(|spec| spec.field(field_id))
}

const FIELD_NAME_TABLE: &[(&str, u32)] = &[
    ("FLAGS", edit_field_id::FLAGS),
    ("COLOR_RGBA", edit_field_id::COLOR_RGBA),
    ("BLAKE3", edit_field_id::BLAKE3),
    ("POS_X", edit_field_id::POS_X),
    ("POS_Y", edit_field_id::POS_Y),
    ("POS_Z", edit_field_id::POS_Z),
    ("NODE_NAME", edit_field_id::NODE_NAME),
    ("NODE_ACTIVE", edit_field_id::NODE_ACTIVE),
    ("MATERIAL_SHADER", edit_field_id::MATERIAL_SHADER),
    ("MATERIAL_METALLIC", edit_field_id::MATERIAL_METALLIC),
    ("MATERIAL_ROUGHNESS", edit_field_id::MATERIAL_ROUGHNESS),
    (
        "MATERIAL_EMISSIVE_RGBA",
        edit_field_id::MATERIAL_EMISSIVE_RGBA,
    ),
    ("LIGHT_KIND", edit_field_id::LIGHT_KIND),
    ("LIGHT_COLOR_RGBA", edit_field_id::LIGHT_COLOR_RGBA),
    ("LIGHT_RANGE", edit_field_id::LIGHT_RANGE),
    ("LIGHT_SPOT_ANGLES", edit_field_id::LIGHT_SPOT_ANGLES),
    ("ROT_QUAT", edit_field_id::ROT_QUAT),
    ("SCALE_X", edit_field_id::SCALE_X),
    ("SCALE_Y", edit_field_id::SCALE_Y),
    ("SCALE_Z", edit_field_id::SCALE_Z),
    ("GRABBABLE_SCALABLE", edit_field_id::GRABBABLE_SCALABLE),
    ("BOX_MESH_SIZE", edit_field_id::BOX_MESH_SIZE),
    ("BOX_MESH_UV_SCALE", edit_field_id::BOX_MESH_UV_SCALE),
    ("MESH_RENDERER_MESH", edit_field_id::MESH_RENDERER_MESH),
    (
        "MESH_RENDERER_MATERIAL",
        edit_field_id::MESH_RENDERER_MATERIAL,
    ),
    ("BOX_COLLIDER_SIZE", edit_field_id::BOX_COLLIDER_SIZE),
    ("BOX_COLLIDER_OFFSET", edit_field_id::BOX_COLLIDER_OFFSET),
    ("SPHERE_MESH_RADIUS", edit_field_id::SPHERE_MESH_RADIUS),
    ("SPHERE_MESH_SEGMENTS", edit_field_id::SPHERE_MESH_SEGMENTS),
    (
        "SPHERE_COLLIDER_RADIUS",
        edit_field_id::SPHERE_COLLIDER_RADIUS,
    ),
    ("CONE_MESH_RADIUS", edit_field_id::CONE_MESH_RADIUS),
    ("CONE_MESH_HEIGHT", edit_field_id::CONE_MESH_HEIGHT),
    ("CONE_MESH_SIDES", edit_field_id::CONE_MESH_SIDES),
    ("CONE_COLLIDER_RADIUS", edit_field_id::CONE_COLLIDER_RADIUS),
    ("CONE_COLLIDER_HEIGHT", edit_field_id::CONE_COLLIDER_HEIGHT),
    ("CONE_COLLIDER_OFFSET", edit_field_id::CONE_COLLIDER_OFFSET),
    ("UI_CANVAS_WIDTH_M", edit_field_id::UI_CANVAS_WIDTH_M),
    ("UI_CANVAS_HEIGHT_M", edit_field_id::UI_CANVAS_HEIGHT_M),
    ("UI_CANVAS_RES_X", edit_field_id::UI_CANVAS_RES_X),
    ("UI_CANVAS_RES_Y", edit_field_id::UI_CANVAS_RES_Y),
    ("UI_CANVAS_BG_COLOR", edit_field_id::UI_CANVAS_BG_COLOR),
    (
        "UI_CANVAS_INTERACTABLE",
        edit_field_id::UI_CANVAS_INTERACTABLE,
    ),
    ("UI_CANVAS_COLLIDER", edit_field_id::UI_CANVAS_COLLIDER),
    ("UI_RECT_ANCHORS", edit_field_id::UI_RECT_ANCHORS),
    ("UI_RECT_OFFSETS", edit_field_id::UI_RECT_OFFSETS),
    (
        "VERTICAL_LAYOUT_SPACING",
        edit_field_id::VERTICAL_LAYOUT_SPACING,
    ),
    (
        "VERTICAL_LAYOUT_PADDING",
        edit_field_id::VERTICAL_LAYOUT_PADDING,
    ),
    (
        "VERTICAL_LAYOUT_ALIGN",
        edit_field_id::VERTICAL_LAYOUT_ALIGN,
    ),
    ("UI_IMAGE_COLOR", edit_field_id::UI_IMAGE_COLOR),
    (
        "UI_IMAGE_BORDER_COLOR",
        edit_field_id::UI_IMAGE_BORDER_COLOR,
    ),
    (
        "UI_IMAGE_CORNER_RADIUS",
        edit_field_id::UI_IMAGE_CORNER_RADIUS,
    ),
    (
        "UI_IMAGE_BORDER_WIDTH",
        edit_field_id::UI_IMAGE_BORDER_WIDTH,
    ),
    ("UI_TEXT_CONTENT", edit_field_id::UI_TEXT_CONTENT),
    ("UI_TEXT_COLOR", edit_field_id::UI_TEXT_COLOR),
    ("UI_TEXT_SIZE", edit_field_id::UI_TEXT_SIZE),
    ("UI_TEXT_ALIGN", edit_field_id::UI_TEXT_ALIGN),
    (
        "UI_BUTTON_HOVER_COLOR",
        edit_field_id::UI_BUTTON_HOVER_COLOR,
    ),
    (
        "UI_BUTTON_PRESS_COLOR",
        edit_field_id::UI_BUTTON_PRESS_COLOR,
    ),
    ("UI_BUTTON_PULSE", edit_field_id::UI_BUTTON_PULSE),
    (
        "RIGID_BODY_MOTION_TYPE",
        edit_field_id::RIGID_BODY_MOTION_TYPE,
    ),
    ("RIGID_BODY_MASS", edit_field_id::RIGID_BODY_MASS),
    (
        "RIGID_BODY_GRAVITY_SCALE",
        edit_field_id::RIGID_BODY_GRAVITY_SCALE,
    ),
    (
        "RIGID_BODY_LINEAR_DAMPING",
        edit_field_id::RIGID_BODY_LINEAR_DAMPING,
    ),
    ("QUAD_MESH_WIDTH", edit_field_id::QUAD_MESH_WIDTH),
    ("QUAD_MESH_DEPTH", edit_field_id::QUAD_MESH_DEPTH),
    (
        "STATIC_MESH_ASSET_URI",
        edit_field_id::STATIC_MESH_ASSET_URI,
    ),
    (
        "HORIZONTAL_LAYOUT_SPACING",
        edit_field_id::HORIZONTAL_LAYOUT_SPACING,
    ),
    (
        "HORIZONTAL_LAYOUT_PADDING",
        edit_field_id::HORIZONTAL_LAYOUT_PADDING,
    ),
    (
        "HORIZONTAL_LAYOUT_ALIGN",
        edit_field_id::HORIZONTAL_LAYOUT_ALIGN,
    ),
    (
        "LAYOUT_ELEMENT_MIN_WIDTH",
        edit_field_id::LAYOUT_ELEMENT_MIN_WIDTH,
    ),
    (
        "LAYOUT_ELEMENT_MIN_HEIGHT",
        edit_field_id::LAYOUT_ELEMENT_MIN_HEIGHT,
    ),
    (
        "LAYOUT_ELEMENT_PREFERRED_WIDTH",
        edit_field_id::LAYOUT_ELEMENT_PREFERRED_WIDTH,
    ),
    (
        "LAYOUT_ELEMENT_PREFERRED_HEIGHT",
        edit_field_id::LAYOUT_ELEMENT_PREFERRED_HEIGHT,
    ),
    (
        "LAYOUT_ELEMENT_FLEXIBLE_WIDTH",
        edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_WIDTH,
    ),
    (
        "LAYOUT_ELEMENT_FLEXIBLE_HEIGHT",
        edit_field_id::LAYOUT_ELEMENT_FLEXIBLE_HEIGHT,
    ),
    (
        "LAYOUT_ELEMENT_IGNORE_LAYOUT",
        edit_field_id::LAYOUT_ELEMENT_IGNORE_LAYOUT,
    ),
    (
        "MASK_SHOW_MASK_GRAPHIC",
        edit_field_id::MASK_SHOW_MASK_GRAPHIC,
    ),
    ("CHECKBOX_CHECKED", edit_field_id::CHECKBOX_CHECKED),
    ("CHECKBOX_CHECK_COLOR", edit_field_id::CHECKBOX_CHECK_COLOR),
    ("CHECKBOX_HOVER_COLOR", edit_field_id::CHECKBOX_HOVER_COLOR),
    ("SLIDER_VALUE", edit_field_id::SLIDER_VALUE),
    ("SLIDER_MIN", edit_field_id::SLIDER_MIN),
    ("SLIDER_MAX", edit_field_id::SLIDER_MAX),
    ("SLIDER_WHOLE_NUMBERS", edit_field_id::SLIDER_WHOLE_NUMBERS),
    ("SLIDER_DIRECTION", edit_field_id::SLIDER_DIRECTION),
    ("SLIDER_FILL_COLOR", edit_field_id::SLIDER_FILL_COLOR),
    ("SLIDER_HANDLE_COLOR", edit_field_id::SLIDER_HANDLE_COLOR),
    (
        "SCROLL_RECT_HORIZONTAL",
        edit_field_id::SCROLL_RECT_HORIZONTAL,
    ),
    ("SCROLL_RECT_VERTICAL", edit_field_id::SCROLL_RECT_VERTICAL),
    (
        "SCROLL_RECT_CONTENT_WIDTH",
        edit_field_id::SCROLL_RECT_CONTENT_WIDTH,
    ),
    (
        "SCROLL_RECT_CONTENT_HEIGHT",
        edit_field_id::SCROLL_RECT_CONTENT_HEIGHT,
    ),
    (
        "SCROLL_RECT_SENSITIVITY",
        edit_field_id::SCROLL_RECT_SENSITIVITY,
    ),
    (
        "INTERACTION_BLOCK_BLOCKS_RAYS",
        edit_field_id::INTERACTION_BLOCK_BLOCKS_RAYS,
    ),
    (
        "INTERACTION_BLOCK_CURSOR_KIND",
        edit_field_id::INTERACTION_BLOCK_CURSOR_KIND,
    ),
    (
        "OUTLINED_ARC_START_ANGLE",
        edit_field_id::OUTLINED_ARC_START_ANGLE,
    ),
    (
        "OUTLINED_ARC_SWEEP_ANGLE",
        edit_field_id::OUTLINED_ARC_SWEEP_ANGLE,
    ),
    (
        "OUTLINED_ARC_INNER_RADIUS",
        edit_field_id::OUTLINED_ARC_INNER_RADIUS,
    ),
    (
        "OUTLINED_ARC_OUTER_RADIUS",
        edit_field_id::OUTLINED_ARC_OUTER_RADIUS,
    ),
    (
        "OUTLINED_ARC_FILL_COLOR",
        edit_field_id::OUTLINED_ARC_FILL_COLOR,
    ),
    (
        "OUTLINED_ARC_BORDER_COLOR",
        edit_field_id::OUTLINED_ARC_BORDER_COLOR,
    ),
    (
        "OUTLINED_ARC_BORDER_WIDTH",
        edit_field_id::OUTLINED_ARC_BORDER_WIDTH,
    ),
    (
        "ARC_LAYOUT_START_ANGLE",
        edit_field_id::ARC_LAYOUT_START_ANGLE,
    ),
    ("ARC_LAYOUT_TOTAL_ARC", edit_field_id::ARC_LAYOUT_TOTAL_ARC),
    (
        "ARC_LAYOUT_SEPARATION",
        edit_field_id::ARC_LAYOUT_SEPARATION,
    ),
    (
        "ARC_LAYOUT_INNER_RADIUS",
        edit_field_id::ARC_LAYOUT_INNER_RADIUS,
    ),
    (
        "ARC_LAYOUT_OUTER_RADIUS",
        edit_field_id::ARC_LAYOUT_OUTER_RADIUS,
    ),
    ("ARC_LAYOUT_CLOCKWISE", edit_field_id::ARC_LAYOUT_CLOCKWISE),
    (
        "ARC_LAYOUT_LABEL_RADIUS",
        edit_field_id::ARC_LAYOUT_LABEL_RADIUS,
    ),
    (
        "SCENE_INSPECTOR_ROOT_ENTITY",
        edit_field_id::SCENE_INSPECTOR_ROOT_ENTITY,
    ),
    (
        "SCENE_INSPECTOR_SELECTED_ENTITY",
        edit_field_id::SCENE_INSPECTOR_SELECTED_ENTITY,
    ),
];

/// Resolve a canonical `edit_field_id` name into its `u32` wire ID.
pub(super) fn field_id_from_name(name: &str) -> Option<u32> {
    FIELD_NAME_TABLE
        .iter()
        .find_map(|&(k, id)| (k == name).then_some(id))
}

/// Resolve a `u32` `edit_field_id` into its canonical DSL name if known.
pub(super) fn field_name_from_id(field_id: u32) -> Option<&'static str> {
    FIELD_NAME_TABLE
        .iter()
        .find_map(|&(k, id)| (id == field_id).then_some(k))
}

/// Parse a channel suffix (`x`/`y`/`z`/`w` or `r`/`g`/`b`/`a`) into [`FormulaFieldChannel`].
pub(super) fn parse_channel_suffix(s: &str) -> Option<FormulaFieldChannel> {
    match s {
        "x" | "r" => Some(FormulaFieldChannel::X),
        "y" | "g" => Some(FormulaFieldChannel::Y),
        "z" | "b" => Some(FormulaFieldChannel::Z),
        "w" | "a" => Some(FormulaFieldChannel::W),
        _ => None,
    }
}

/// Canonical lowercase channel suffix for formatting (`Whole` returns `None`).
pub(super) const fn format_channel_suffix(channel: FormulaFieldChannel) -> Option<&'static str> {
    match channel {
        FormulaFieldChannel::Whole => None,
        FormulaFieldChannel::X => Some("x"),
        FormulaFieldChannel::Y => Some("y"),
        FormulaFieldChannel::Z => Some("z"),
        FormulaFieldChannel::W => Some("w"),
    }
}

/// Infer the [`FormulaValueType`] produced when reading `(field_id, channel)` from a component.
///
/// Mirrors `kernel::formula_registry::prop_to_formula_value`. Returns `None` fail-closed if the
/// field is unknown, non-formula-readable (e.g. UTF-8 text/URI), or the channel is invalid.
pub(super) fn infer_read_field_type(
    field_id: u32,
    channel: FormulaFieldChannel,
) -> Option<FormulaValueType> {
    if !known_field_id(field_id) {
        return None;
    }
    let spec = lookup_component_field_spec(field_id)?;
    match (spec.kind, channel) {
        (FieldValueKind::Bool, FormulaFieldChannel::Whole) => Some(FormulaValueType::Bool),
        (
            FieldValueKind::U32Enum { .. }
            | FieldValueKind::U32Range { .. }
            | FieldValueKind::U32Flags
            | FieldValueKind::TriggerPulse,
            FormulaFieldChannel::Whole,
        ) => Some(FormulaValueType::I32),
        (
            FieldValueKind::F32Range { .. } | FieldValueKind::F32Positive,
            FormulaFieldChannel::Whole,
        ) => Some(FormulaValueType::F32),
        (FieldValueKind::F32x3, FormulaFieldChannel::Whole) => Some(FormulaValueType::Vec3),
        (
            FieldValueKind::F32x3,
            FormulaFieldChannel::X | FormulaFieldChannel::Y | FormulaFieldChannel::Z,
        ) => Some(FormulaValueType::F32),
        (FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba, FormulaFieldChannel::Whole) => {
            Some(FormulaValueType::Quat)
        }
        (
            FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba,
            FormulaFieldChannel::X
            | FormulaFieldChannel::Y
            | FormulaFieldChannel::Z
            | FormulaFieldChannel::W,
        ) => Some(FormulaValueType::F32),
        (FieldValueKind::EntityRef, FormulaFieldChannel::Whole) => {
            Some(FormulaValueType::EntityRef)
        }
        (FieldValueKind::ComponentRef { .. }, FormulaFieldChannel::Whole) => {
            Some(FormulaValueType::ComponentRef)
        }
        _ => None,
    }
}

/// True iff `field_id` is forbidden as a Formula write target (self-rewrite or unknown).
pub(super) fn is_forbidden_write_field(field_id: u32) -> bool {
    !known_field_id(field_id) || is_logic_field_id(field_id) || is_formula_field_id(field_id)
}

/// Validate whether `value_type` can be written to `(field_id, channel)`.
///
/// Mirrors `kernel::formula_registry::build_component_prop_write`.
/// Returns `Ok(())` on match, `Err(expected_desc)` on type mismatch, or `None` if the channel is
/// structurally invalid for the field.
pub(super) fn check_write_field_type(
    field_id: u32,
    channel: FormulaFieldChannel,
    value_type: FormulaValueType,
) -> Option<Result<(), &'static str>> {
    let spec = lookup_component_field_spec(field_id)?;
    match (spec.kind, channel) {
        (FieldValueKind::Bool, FormulaFieldChannel::Whole) => Some(
            (value_type == FormulaValueType::Bool)
                .then_some(())
                .ok_or("Bool"),
        ),
        (
            FieldValueKind::U32Enum { .. } | FieldValueKind::U32Range { .. },
            FormulaFieldChannel::Whole,
        ) => Some(
            (value_type == FormulaValueType::I32)
                .then_some(())
                .ok_or("I32"),
        ),
        (
            FieldValueKind::F32Range { .. } | FieldValueKind::F32Positive,
            FormulaFieldChannel::Whole,
        ) => Some(
            (value_type == FormulaValueType::F32)
                .then_some(())
                .ok_or("F32"),
        ),
        (FieldValueKind::F32x3, FormulaFieldChannel::Whole) => Some(
            (value_type == FormulaValueType::Vec3)
                .then_some(())
                .ok_or("Vec3"),
        ),
        (
            FieldValueKind::F32x3,
            FormulaFieldChannel::X | FormulaFieldChannel::Y | FormulaFieldChannel::Z,
        ) => Some(
            (value_type == FormulaValueType::F32)
                .then_some(())
                .ok_or("F32"),
        ),
        (FieldValueKind::F32x4 { .. }, FormulaFieldChannel::Whole) => Some(
            (value_type == FormulaValueType::Quat)
                .then_some(())
                .ok_or("Quat"),
        ),
        (FieldValueKind::ColorRgba, FormulaFieldChannel::Whole) => Some(
            matches!(value_type, FormulaValueType::Quat | FormulaValueType::Vec3)
                .then_some(())
                .ok_or("Quat or Vec3"),
        ),
        (
            FieldValueKind::F32x4 { .. } | FieldValueKind::ColorRgba,
            FormulaFieldChannel::X
            | FormulaFieldChannel::Y
            | FormulaFieldChannel::Z
            | FormulaFieldChannel::W,
        ) => Some(
            (value_type == FormulaValueType::F32)
                .then_some(())
                .ok_or("F32"),
        ),
        _ => None,
    }
}

/// Resolve a parsed field specification (canonical name or numeric `field(id)`) fail-closed.
pub(super) fn resolve_field_id(spec: &ParsedFieldSpec) -> Result<u32, FormulaDslError> {
    match spec {
        ParsedFieldSpec::Name(name, span) => field_id_from_name(name).ok_or_else(|| {
            FormulaDslError::new(
                *span,
                FormulaDslErrorKind::UnknownField { name: name.clone() },
            )
        }),
        ParsedFieldSpec::Numeric(id, span) => {
            if known_field_id(*id) {
                Ok(*id)
            } else {
                Err(FormulaDslError::new(
                    *span,
                    FormulaDslErrorKind::UnknownField {
                        name: format!("field({id})"),
                    },
                ))
            }
        }
    }
}

/// Validate a write value type against `(field_id, channel)` fail-closed.
pub(super) fn validate_write_type(
    span: FormulaDslSpan,
    field_id: u32,
    channel: FormulaFieldChannel,
    val_ty: FormulaValueType,
) -> Result<(), FormulaDslError> {
    match check_write_field_type(field_id, channel, val_ty) {
        Some(Ok(())) => Ok(()),
        Some(Err(expected)) => Err(FormulaDslError::new(
            span,
            FormulaDslErrorKind::TypeMismatch {
                expected: expected.to_owned(),
                found: val_ty.as_str().to_owned(),
            },
        )),
        None => Err(FormulaDslError::new(
            span,
            FormulaDslErrorKind::InvalidChannel { field_id, channel },
        )),
    }
}
