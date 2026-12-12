//! Data-driven Property Schema for Spatial Lens Inspector (R0-3 / I-1).
//!
//! Guarantees:
//! - Zero per-frame heap allocation when emitting rows for `Float`, `Vec3`, `Color`, `Bool`, `Enum`.
//! - Deterministic `binding_id` range per descriptor (`binding_base .. binding_base + binding_count()`).
//! - Unidirectional dependency: generic schema types here do not depend on specific components
//!   (Transform / Light / Material schemas live in their respective callers).
//! - Non-overlapping fixed label column (`DEFAULT_LABEL_W = 92.0`) so multi-character labels
//!   (`Shader`, `Metal`, `Rough`, `Position`, etc.) never collide with value widgets (I-1).
//!
//! Non-guarantees:
//! - Interactive Color picker modal (channels are exposed as numeric slots).

#![forbid(unsafe_code)]

use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::{Color as LayoutColor, Rect as LayoutRect};

/// Default fixed label column width (px) — wide enough for ASCII property names without overlap.
pub const DEFAULT_LABEL_W: f32 = 92.0;

/// Supported widget kinds in the Inspector Property Schema.
#[derive(Clone, Copy, Debug, PartialEq)]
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
pub enum PropertyValue {
    Float(f64),
    Vec3([f64; 3]),
    /// Constructed by Color schema rows / tests; live Material color still emits Float channels.
    #[allow(dead_code)]
    // P2-2: 公開API — Color row emitter; production still packs Float for MR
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

/// Layout metrics passed from `extract.rs` so schema emission shares exact pane geometry (I-1).
#[derive(Clone, Copy, Debug)]
pub struct SchemaLayoutMetrics {
    /// Left X coordinate of the content area (canvas y-down).
    pub origin_x: f32,
    /// Top Y coordinate where the first row starts (already adjusted for scroll).
    pub start_y: f32,
    /// Visible clip top Y (rows completely above this are culled).
    pub clip_top: f32,
    /// Visible clip bottom Y (rows completely below this are culled).
    pub clip_bottom: f32,
    /// Available content width inside the Inspector pane.
    pub width_px: f32,
    /// Fixed label column width (use [`DEFAULT_LABEL_W`]).
    pub label_w: f32,
    pub pad: f32,
    pub row_h: f32,
    pub text_color: LayoutColor,
    pub row_fill: LayoutColor,
    pub hot_fill: LayoutColor,
    pub hovered_binding: u32,
    pub label_scale: f32,
    pub advance_scale: f32,
}

/// Emit schema-driven Inspector widgets into `view` (canvas y-down, clipped to `[clip_top, clip_bottom]`).
///
/// Returns the Y coordinate immediately after the last emitted (or culled) row.
pub fn emit_schema_rows(
    view: &mut AdaptedViewBuilder<'_>,
    rows: &[PropertyRow<'_>],
    m: SchemaLayoutMetrics,
) -> f32 {
    let mut y = m.start_y;
    let label_x = m.origin_x + m.pad;
    let label_w = m.label_w.max(40.0);
    let field_x = label_x + label_w + 6.0;
    let field_w = (m.origin_x + m.width_px - m.pad - field_x).max(0.0);

    for row in rows {
        match (row.desc.kind, row.value) {
            (
                PropertyKind::Vec3 {
                    decimals,
                    axis_labels,
                },
                PropertyValue::Vec3(xyz),
            ) => {
                // Resonite-style single compact row: `Label | X [val] Y [val] Z [val]`.
                if y + m.row_h > m.clip_top && y < m.clip_bottom {
                    push_row_label(view, m, label_x, y, label_w, row.desc.label);
                    let axis_gap = 4.0;
                    let cell_w = ((field_w - axis_gap * 2.0) / 3.0).max(20.0);
                    let tag_w = 14.0;
                    for axis in 0..3 {
                        let binding = row.desc.binding_base.saturating_add(axis as u32);
                        let cx = field_x + (axis as f32) * (cell_w + axis_gap);
                        let fill = if m.hovered_binding == binding {
                            m.hot_fill
                        } else {
                            m.row_fill
                        };
                        view.push_rect_bound(
                            binding,
                            LayoutRect::new(cx, y + 2.0, cell_w, m.row_h - 4.0),
                            fill,
                            None,
                            None,
                        );
                        view.push_label_bound(
                            0,
                            LayoutRect::new(cx + 3.0, y + 5.0, tag_w, m.row_h - 10.0),
                            LabelText::Static(axis_labels[axis]),
                            m.text_color,
                            m.label_scale * 0.85,
                            Some(m.advance_scale),
                        );
                        let num_w = (cell_w - tag_w - 4.0).max(8.0);
                        view.push_direct_number(
                            binding,
                            LayoutRect::new(cx + tag_w + 2.0, y + 2.0, num_w, m.row_h - 4.0),
                            m.text_color,
                            xyz[axis],
                            decimals,
                        );
                    }
                }
                y += m.row_h;
            }
            (PropertyKind::Float { decimals, .. }, PropertyValue::Float(v)) => {
                if y + m.row_h > m.clip_top && y < m.clip_bottom {
                    let binding = row.desc.binding_base;
                    let fill = if m.hovered_binding == binding {
                        m.hot_fill
                    } else {
                        m.row_fill
                    };
                    push_row_label(view, m, label_x, y, label_w, row.desc.label);
                    let rect = LayoutRect::new(field_x, y + 2.0, field_w, m.row_h - 4.0);
                    view.push_rect_bound(binding, rect, fill, None, None);
                    view.push_direct_number(binding, rect, m.text_color, v, decimals);
                }
                y += m.row_h;
            }
            (PropertyKind::Bool, PropertyValue::Bool(flag)) => {
                if y + m.row_h > m.clip_top && y < m.clip_bottom {
                    let binding = row.desc.binding_base;
                    let fill = if m.hovered_binding == binding {
                        m.hot_fill
                    } else {
                        m.row_fill
                    };
                    push_row_label(view, m, label_x, y, label_w, row.desc.label);
                    let rect =
                        LayoutRect::new(field_x, y + 2.0, 56.0_f32.min(field_w), m.row_h - 4.0);
                    view.push_rect_bound(binding, rect, fill, None, None);
                    view.push_label_bound(
                        0,
                        LayoutRect::new(field_x + 8.0, y + 5.0, 44.0, m.row_h - 10.0),
                        LabelText::Static(if flag { "ON" } else { "OFF" }),
                        m.text_color,
                        m.label_scale,
                        Some(m.advance_scale),
                    );
                }
                y += m.row_h;
            }
            (PropertyKind::Enum { variants }, PropertyValue::Enum(idx)) => {
                if y + m.row_h > m.clip_top && y < m.clip_bottom {
                    let binding = row.desc.binding_base;
                    let fill = if m.hovered_binding == binding {
                        m.hot_fill
                    } else {
                        m.row_fill
                    };
                    push_row_label(view, m, label_x, y, label_w, row.desc.label);
                    let text = variants.get(idx).copied().unwrap_or("?");
                    let rect = LayoutRect::new(field_x, y + 2.0, field_w, m.row_h - 4.0);
                    view.push_rect_bound(binding, rect, fill, None, None);
                    view.push_label_bound(
                        0,
                        LayoutRect::new(
                            field_x + 6.0,
                            y + 5.0,
                            (field_w - 10.0).max(0.0),
                            m.row_h - 10.0,
                        ),
                        LabelText::Static(text),
                        m.text_color,
                        m.label_scale,
                        Some(m.advance_scale),
                    );
                }
                y += m.row_h;
            }
            (PropertyKind::Color, PropertyValue::Color(rgba)) => {
                // Emit 4 compact numeric channels (R/G/B/A) using consecutive binding slots.
                const CH_LABELS: [&str; 4] = ["R", "G", "B", "A"];
                for ch in 0..4 {
                    if y + m.row_h > m.clip_top && y < m.clip_bottom {
                        let binding = row.desc.binding_base.saturating_add(ch as u32);
                        let fill = if m.hovered_binding == binding {
                            m.hot_fill
                        } else {
                            m.row_fill
                        };
                        push_row_label(view, m, label_x, y, label_w, CH_LABELS[ch]);
                        let rect = LayoutRect::new(field_x, y + 2.0, field_w, m.row_h - 4.0);
                        view.push_rect_bound(binding, rect, fill, None, None);
                        view.push_direct_number(binding, rect, m.text_color, rgba[ch] as f64, 2);
                    }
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
    y
}

#[inline]
fn push_row_label(
    view: &mut AdaptedViewBuilder<'_>,
    m: SchemaLayoutMetrics,
    label_x: f32,
    y: f32,
    label_w: f32,
    text: &'static str,
) {
    view.push_label_bound(
        0,
        LayoutRect::new(label_x, y + 5.0, label_w, m.row_h - 10.0),
        LabelText::Static(text),
        m.text_color,
        m.label_scale,
        Some(m.advance_scale),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_metrics(clip_bottom: f32) -> SchemaLayoutMetrics {
        SchemaLayoutMetrics {
            origin_x: 0.0,
            start_y: 8.0,
            clip_top: 0.0,
            clip_bottom,
            width_px: 420.0,
            label_w: DEFAULT_LABEL_W,
            pad: 8.0,
            row_h: 28.0,
            text_color: LayoutColor::rgba(1.0, 1.0, 1.0, 1.0),
            row_fill: LayoutColor::rgba(1.0, 1.0, 1.0, 0.06),
            hot_fill: LayoutColor::rgba(1.0, 1.0, 1.0, 0.14),
            hovered_binding: 0,
            label_scale: 16.0,
            advance_scale: 0.6,
        }
    }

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
    fn emit_schema_rows_covers_all_property_kinds_and_non_overlapping_labels() {
        const TEST_SCHEMA: &[PropertyDescriptor] = &[
            PropertyDescriptor {
                binding_base: 0x8100_0000,
                label: "Position",
                kind: PropertyKind::Vec3 {
                    decimals: 3,
                    axis_labels: ["X", "Y", "Z"],
                },
                edit_field_ids: &[10, 11, 12],
            },
            PropertyDescriptor {
                binding_base: 0x8100_0010,
                label: "Metallic",
                kind: PropertyKind::Float {
                    decimals: 2,
                    min: 0.0,
                    max: 10.0,
                },
                edit_field_ids: &[100],
            },
            PropertyDescriptor {
                binding_base: 0x8100_0020,
                label: "Active",
                kind: PropertyKind::Bool,
                edit_field_ids: &[101],
            },
            PropertyDescriptor {
                binding_base: 0x8100_0030,
                label: "Shader",
                kind: PropertyKind::Enum {
                    variants: &["Dir", "Point", "Spot"],
                },
                edit_field_ids: &[102],
            },
            PropertyDescriptor {
                binding_base: 0x8100_0040,
                label: "Color",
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
        let end_y = emit_schema_rows(&mut view, &rows, test_metrics(400.0));

        assert!(end_y > 8.0 + 7.0 * 28.0);
        // All bindings emitted.
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0002));
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0010));
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0020));
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0030));
        assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0043));

        // Verify label column (x=8..100) never overlaps bound value widgets (x >= 106).
        let label_right = 8.0 + DEFAULT_LABEL_W;
        for p in &layout.paint.prims {
            if p.key.0 != 0 {
                assert!(
                    p.rect[0] >= label_right + 5.0,
                    "bound widget x={} overlaps label_right={label_right}",
                    p.rect[0]
                );
            }
        }

        // Height clip: clip_bottom=64 allows only first 2 rows (y=8..36, 36..64).
        let mut clipped = crate::system_ui::paint::AdaptedLayout::default();
        let mut view2 = AdaptedViewBuilder::new(&mut clipped);
        emit_schema_rows(&mut view2, &rows, test_metrics(64.0));

        assert!(clipped.paint.prims.iter().any(|p| p.key.0 == 0x8100_0000));
        assert!(clipped.paint.prims.iter().any(|p| p.key.0 == 0x8100_0010));
        assert!(!clipped.paint.prims.iter().any(|p| p.key.0 == 0x8100_0020));
    }
}
