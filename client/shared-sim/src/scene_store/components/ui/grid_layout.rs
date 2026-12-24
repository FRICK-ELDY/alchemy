//! `GridLayout` component specification (`UI / Layout` category, band `4400..=4499` · s-1119).
//!
//! Guarantees:
//! - Defines uniform 2D grid cell dimensions + gaps (`[cell_w, cell_h, spacing_x, spacing_y]`),
//!   padding (`[top, right, bottom, left]`), fixed or auto column count (`0 = auto`, `1..=64`),
//!   and alignment (`Start/Center/End/Stretch`) with fail-closed validation.
//!
//! Non-guarantees:
//! - Variable-span CSS Grid tracks or masonry packing (see `client/app/src/world_ui/layout`).

use alchemy_protocol::edit_field_id;

use crate::scene_store::components::catalog::ComponentKind;
use crate::scene_store::components::roles::ComponentRole;
use crate::scene_store::components::spec::{
    decode_f32x4_prop, decode_u32_prop, encode_f32x4_prop, encode_u32_prop, ComponentCategory,
    ComponentSpec, FieldSpec, FieldValueKind,
};
use crate::scene_store::PropValue;

/// Default `[cell_w, cell_h, spacing_x, spacing_y]` in virtual pixels.
pub const GRID_LAYOUT_DEFAULT_CELL_SIZE: [f32; 4] = [120.0, 96.0, 8.0, 8.0];
/// Default inner padding `[top, right, bottom, left]` in virtual pixels.
pub const GRID_LAYOUT_DEFAULT_PADDING: [f32; 4] = [8.0, 8.0, 8.0, 8.0];
/// Maximum finite cell dimension in virtual pixels.
pub const GRID_LAYOUT_MAX_CELL_PX: f32 = 4096.0;
/// Maximum finite cell gap or padding in virtual pixels.
pub const GRID_LAYOUT_MAX_SPACING_PX: f32 = 512.0;
/// Maximum fixed column count (`0` means auto-fit from container width).
pub const GRID_LAYOUT_MAX_COLUMNS: u32 = 64;

static GRID_LAYOUT_ALIGN_LABELS: &[&str] = &["Start", "Center", "End", "Stretch"];

fn validate_cell_size(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4(c)
            if c[0].is_finite()
                && c[1].is_finite()
                && c[2].is_finite()
                && c[3].is_finite()
                && (1.0..=GRID_LAYOUT_MAX_CELL_PX).contains(&c[0])
                && (1.0..=GRID_LAYOUT_MAX_CELL_PX).contains(&c[1])
                && (0.0..=GRID_LAYOUT_MAX_SPACING_PX).contains(&c[2])
                && (0.0..=GRID_LAYOUT_MAX_SPACING_PX).contains(&c[3])
    )
}

fn validate_padding(v: &PropValue) -> bool {
    matches!(
        v,
        PropValue::F32x4(p)
            if p.iter().all(|x| x.is_finite() && (0.0..=GRID_LAYOUT_MAX_SPACING_PX).contains(x))
    )
}

fn validate_columns(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(c) if *c <= GRID_LAYOUT_MAX_COLUMNS)
}

fn validate_align(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(a) if *a <= 3)
}

/// Sparse field specifications for [`ComponentKind::GridLayout`].
pub static GRID_LAYOUT_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::GRID_LAYOUT_CELL_SIZE,
        label: "Cell & Gap",
        kind: FieldValueKind::F32x4 {
            labels: ["W", "H", "GX", "GY"],
            min: 0.0,
            max: GRID_LAYOUT_MAX_CELL_PX,
        },
        default_value: || PropValue::F32x4(GRID_LAYOUT_DEFAULT_CELL_SIZE),
        validate: validate_cell_size,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::GRID_LAYOUT_PADDING,
        label: "Padding",
        kind: FieldValueKind::F32x4 {
            labels: ["T", "R", "B", "L"],
            min: 0.0,
            max: GRID_LAYOUT_MAX_SPACING_PX,
        },
        default_value: || PropValue::F32x4(GRID_LAYOUT_DEFAULT_PADDING),
        validate: validate_padding,
        wire_encode: encode_f32x4_prop,
        wire_decode: decode_f32x4_prop,
    },
    FieldSpec {
        field_id: edit_field_id::GRID_LAYOUT_COLUMNS,
        label: "Columns",
        kind: FieldValueKind::U32Range {
            min: 0,
            max: GRID_LAYOUT_MAX_COLUMNS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_columns,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::GRID_LAYOUT_ALIGN,
        label: "Align",
        kind: FieldValueKind::U32Enum {
            labels: GRID_LAYOUT_ALIGN_LABELS,
        },
        default_value: || PropValue::U32(0),
        validate: validate_align,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::GridLayout`].
pub static GRID_LAYOUT_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::GridLayout,
    title: "GridLayout",
    role: ComponentRole::Ui,
    category: ComponentCategory::UI,
    category_path: &["UI", "Layout"],
    arena_summary_bit: None,
    fields: GRID_LAYOUT_FIELD_SPECS,
};
