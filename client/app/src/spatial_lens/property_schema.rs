//! Data-driven Property Schema for Spatial Lens Inspector (R0-3).
//!
//! Guarantees:
//! - Zero per-frame heap allocation when emitting rows for `Float`, `Vec3`, `Color`, `Bool`, `Enum`.
//! - Deterministic `binding_id` range per descriptor (`binding_base .. binding_base + binding_count()`).
//! - Unidirectional dependency: generic schema types here do not depend on specific components
//!   (Transform / Light / Material schemas live in their respective callers).
//!
//! Non-guarantees:
//! - Interactive Color picker / Bool toggle / Enum dropdown click handling (wired in R1-4 when
//!   Light / Material components connect to `EditSetField`).

#![forbid(unsafe_code)]

use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::{Color as LayoutColor, Rect as LayoutRect};

/// Supported widget kinds in the Inspector Property Schema.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(dead_code)] // Color / Bool / Enum are consumed by R1-4 Light / Material schemas.
pub enum PropertyKind {
    Float {
        decimals: u8,
        /// Input scrub clamp range (applied by interactive editors in R1-4).
        min: f64,
        /// Input scrub clamp range (applied by interactive editors in R1-4).
        max: f64,
    },
    Vec3 {
        decimals: u8,
        axis_labels: [&'static str; 3],
    },
    Color,
    Bool,
    Enum {
        variants: &'static [&'static str],
    },
}

/// Static schema entry describing one component property.
#[derive(Clone, Copy, Debug)]
pub struct PropertyDescriptor {
    pub binding_base: u32,
    pub label: &'static str,
    pub kind: PropertyKind,
    /// Wire `alchemy_protocol::edit_field_id::*` per sub-slot. Empty slice = read-only.
    pub edit_field_ids: &'static [u32],
}

impl PropertyDescriptor {
    /// Number of consecutive `binding_id` slots consumed by this property.
    #[inline]
    pub const fn binding_count(&self) -> u32 {
        match self.kind {
            PropertyKind::Vec3 { .. } => 3,
            PropertyKind::Color => 4,
            PropertyKind::Float { .. } | PropertyKind::Bool | PropertyKind::Enum { .. } => 1,
        }
    }

    /// Map a hit `binding_id` to its wire `edit_field_id` when editable and in range.
    #[inline]
    pub fn decode_edit_field(&self, binding: u32) -> Option<u32> {
        let offset = binding.checked_sub(self.binding_base)?;
        if offset >= self.binding_count() {
            return None;
        }
        self.edit_field_ids.get(offset as usize).copied()
    }
}

/// Runtime value paired with a [`PropertyDescriptor`] for one Inspector frame.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(dead_code)] // Color / Bool / Enum are consumed by R1-4 Light / Material schemas.
pub enum PropertyValue {
    Float(f64),
    Vec3([f64; 3]),
    Color([f32; 4]),
    Bool(bool),
    Enum(usize),
}

/// One schema-driven row to emit into the Inspector panel.
#[derive(Clone, Copy, Debug)]
pub struct PropertyRow<'a> {
    pub desc: &'a PropertyDescriptor,
    pub value: PropertyValue,
}

/// Look up the wire `edit_field_id` for `binding` across a component schema slice.
#[inline]
pub fn decode_schema_edit_field(schema: &[PropertyDescriptor], binding: u32) -> Option<u32> {
    for desc in schema {
        if let Some(field_id) = desc.decode_edit_field(binding) {
            return Some(field_id);
        }
    }
    None
}

/// Layout metrics passed from `extract.rs` so schema emission shares exact panel geometry.
#[derive(Clone, Copy, Debug)]
pub struct SchemaLayoutMetrics {
    pub card_top: f32,
    pub width_px: f32,
    pub height_px: f32,
    pub pad: f32,
    pub row_h: f32,
    pub text_color: LayoutColor,
    pub label_scale: f32,
    pub advance_scale: f32,
}

/// Emit schema-driven Inspector widgets into `view` (canvas y-down, clipped to panel height).
pub fn emit_schema_rows(
    view: &mut AdaptedViewBuilder<'_>,
    rows: &[PropertyRow<'_>],
    m: SchemaLayoutMetrics,
) {
    let mut y = (m.card_top + m.pad).min(m.height_px - m.pad - m.row_h);
    let label_w = 16.0;
    let field_x = m.pad * 2.0 + label_w + 4.0;
    let field_w = (m.width_px - 4.0 * m.pad - label_w - 4.0).max(0.0);

    for row in rows {
        match (row.desc.kind, row.value) {
            (
                PropertyKind::Vec3 {
                    decimals,
                    axis_labels,
                },
                PropertyValue::Vec3(xyz),
            ) => {
                for axis in 0..3 {
                    if y + m.row_h > m.height_px - m.pad {
                        return;
                    }
                    let binding = row.desc.binding_base.saturating_add(axis as u32);
                    push_row_label(view, m, y, label_w, axis_labels[axis]);
                    let rect = LayoutRect::new(field_x, y, field_w, m.row_h - 4.0);
                    view.push_direct_number(binding, rect, m.text_color, xyz[axis], decimals);
                    y += m.row_h;
                }
            }
            (PropertyKind::Float { decimals, .. }, PropertyValue::Float(v)) => {
                if y + m.row_h > m.height_px - m.pad {
                    return;
                }
                push_row_label(view, m, y, label_w, row.desc.label);
                let rect = LayoutRect::new(field_x, y, field_w, m.row_h - 4.0);
                view.push_direct_number(row.desc.binding_base, rect, m.text_color, v, decimals);
                y += m.row_h;
            }
            (PropertyKind::Bool, PropertyValue::Bool(flag)) => {
                if y + m.row_h > m.height_px - m.pad {
                    return;
                }
                push_row_label(view, m, y, label_w, row.desc.label);
                let rect = LayoutRect::new(field_x, y + 4.0, field_w, m.row_h - 8.0);
                view.push_label_bound(
                    row.desc.binding_base,
                    rect,
                    LabelText::Static(if flag { "ON" } else { "OFF" }),
                    m.text_color,
                    m.label_scale,
                    Some(m.advance_scale),
                );
                y += m.row_h;
            }
            (PropertyKind::Enum { variants }, PropertyValue::Enum(idx)) => {
                if y + m.row_h > m.height_px - m.pad {
                    return;
                }
                push_row_label(view, m, y, label_w, row.desc.label);
                let text = variants.get(idx).copied().unwrap_or("?");
                let rect = LayoutRect::new(field_x, y + 4.0, field_w, m.row_h - 8.0);
                // Bind hit target on the backing pill; MSDF glyph labels always keep binding_id=0.
                view.push_rect_bound(
                    row.desc.binding_base,
                    rect,
                    crate::system_ui::Color::rgba(1.0, 1.0, 1.0, 0.09),
                    None,
                    None,
                );
                view.push_label_bound(
                    0,
                    rect,
                    LabelText::Static(text),
                    m.text_color,
                    m.label_scale,
                    Some(m.advance_scale),
                );
                y += m.row_h;
            }
            (PropertyKind::Color, PropertyValue::Color(rgba)) => {
                // Emit 4 compact numeric channels (R/G/B/A) using consecutive binding slots.
                const CH_LABELS: [&str; 4] = ["R", "G", "B", "A"];
                for ch in 0..4 {
                    if y + m.row_h > m.height_px - m.pad {
                        return;
                    }
                    let binding = row.desc.binding_base.saturating_add(ch as u32);
                    push_row_label(view, m, y, label_w, CH_LABELS[ch]);
                    let rect = LayoutRect::new(field_x, y, field_w, m.row_h - 4.0);
                    view.push_direct_number(binding, rect, m.text_color, rgba[ch] as f64, 2);
                    y += m.row_h;
                }
            }
            _ => {
                // Kind/value mismatch: catch in debug builds, fail-closed skip in release.
                debug_assert!(
                    false,
                    "PropertyKind/PropertyValue mismatch for `{}`",
                    row.desc.label
                );
            }
        }
    }
}

#[inline]
fn push_row_label(
    view: &mut AdaptedViewBuilder<'_>,
    m: SchemaLayoutMetrics,
    y: f32,
    label_w: f32,
    text: &'static str,
) {
    view.push_label_bound(
        0,
        LayoutRect::new(m.pad * 2.0, y + 4.0, label_w, m.row_h - 8.0),
        LabelText::Static(text),
        m.text_color,
        m.label_scale,
        Some(m.advance_scale),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_schema_edit_field_maps_editable_and_rejects_readonly() {
        const SCHEMA: &[PropertyDescriptor] = &[
            PropertyDescriptor {
                binding_base: 0x8000_0001,
                label: "Pos",
                kind: PropertyKind::Vec3 {
                    decimals: 3,
                    axis_labels: ["X", "Y", "Z"],
                },
                edit_field_ids: &[4, 5, 6],
            },
            PropertyDescriptor {
                binding_base: 0x8000_0004,
                label: "R",
                kind: PropertyKind::Float {
                    decimals: 0,
                    min: 0.0,
                    max: f64::MAX,
                },
                edit_field_ids: &[],
            },
        ];
        assert_eq!(decode_schema_edit_field(SCHEMA, 0x8000_0001), Some(4));
        assert_eq!(decode_schema_edit_field(SCHEMA, 0x8000_0002), Some(5));
        assert_eq!(decode_schema_edit_field(SCHEMA, 0x8000_0003), Some(6));
        assert_eq!(decode_schema_edit_field(SCHEMA, 0x8000_0004), None);
        assert_eq!(decode_schema_edit_field(SCHEMA, 0), None);
    }

    #[test]
    fn emit_schema_rows_covers_all_property_kinds_and_clips_to_height() {
        const TEST_SCHEMA: &[PropertyDescriptor] = &[
            PropertyDescriptor {
                binding_base: 0x8100_0000,
                label: "P",
                kind: PropertyKind::Vec3 {
                    decimals: 3,
                    axis_labels: ["X", "Y", "Z"],
                },
                edit_field_ids: &[10, 11, 12],
            },
            PropertyDescriptor {
                binding_base: 0x8100_0010,
                label: "I",
                kind: PropertyKind::Float {
                    decimals: 2,
                    min: 0.0,
                    max: 10.0,
                },
                edit_field_ids: &[100],
            },
            PropertyDescriptor {
                binding_base: 0x8100_0020,
                label: "E",
                kind: PropertyKind::Bool,
                edit_field_ids: &[101],
            },
            PropertyDescriptor {
                binding_base: 0x8100_0030,
                label: "M",
                kind: PropertyKind::Enum {
                    variants: &["Dir", "Point", "Spot"],
                },
                edit_field_ids: &[102],
            },
            PropertyDescriptor {
                binding_base: 0x8100_0040,
                label: "C",
                kind: PropertyKind::Color,
                edit_field_ids: &[103, 104, 105, 106],
            },
        ];

        let rows = [
            PropertyRow {
                desc: &TEST_SCHEMA[0],
                value: PropertyValue::Vec3([1.0, 2.0, 3.0]),
            },
            PropertyRow {
                desc: &TEST_SCHEMA[1],
                value: PropertyValue::Float(1.5),
            },
            PropertyRow {
                desc: &TEST_SCHEMA[2],
                value: PropertyValue::Bool(false),
            },
            PropertyRow {
                desc: &TEST_SCHEMA[3],
                value: PropertyValue::Enum(99), // out-of-range → "?" fallback
            },
            PropertyRow {
                desc: &TEST_SCHEMA[4],
                value: PropertyValue::Color([1.0, 0.5, 0.25, 1.0]),
            },
        ];

        let mut layout = crate::system_ui::paint::AdaptedLayout::default();
        let mut view = AdaptedViewBuilder::new(&mut layout);
        emit_schema_rows(
            &mut view,
            &rows,
            SchemaLayoutMetrics {
                card_top: 0.0,
                width_px: 300.0,
                height_px: 400.0,
                pad: 8.0,
                row_h: 28.0,
                text_color: LayoutColor::rgba(1.0, 1.0, 1.0, 1.0),
                label_scale: 16.0,
                advance_scale: 0.6,
            },
        );
        drop(view);
        // 3 (Vec3) + 1 (Float) + 1 (Bool) + 1 (Enum: label + hit pill + value) + 4 (Color) = 21 prims.
        assert_eq!(layout.paint.prims.len(), 21);
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0002));
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0010));
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0020));
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0030));
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0043));

        // Height clip: panel tall enough for only 2 rows (8 + 2*28 + 8 = 72 px).
        let mut clipped = crate::system_ui::paint::AdaptedLayout::default();
        let mut view2 = AdaptedViewBuilder::new(&mut clipped);
        emit_schema_rows(
            &mut view2,
            &rows,
            SchemaLayoutMetrics {
                card_top: 0.0,
                width_px: 300.0,
                height_px: 72.0,
                pad: 8.0,
                row_h: 28.0,
                text_color: LayoutColor::rgba(1.0, 1.0, 1.0, 1.0),
                label_scale: 16.0,
                advance_scale: 0.6,
            },
        );
        drop(view2);
        assert_eq!(clipped.paint.prims.len(), 4);
    }
}
