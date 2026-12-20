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
        PropertyDescriptor {
            binding_base: 0x8100_0050,
            label: "Anchors",
            kind: PropertyKind::Vec4 {
                decimals: 2,
                axis_labels: ["X0", "Y0", "X1", "Y1"],
            },
            edit_field_ids: &[],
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
        PropertyRow {
            desc: &TEST_SCHEMA[5],
            value: PropertyValue::Vec4([0.0, 0.25, 0.75, 1.0]),
        },
    ];

    let mut layout = crate::system_ui::paint::AdaptedLayout::default();
    let mut view = AdaptedViewBuilder::new(&mut layout);
    let end_y = emit_schema_rows(&mut view, &rows, test_metrics(400.0));

    assert!(end_y > 8.0 + 8.0 * 28.0);
    // All bindings emitted (including all 4 Vec4 sub-slots).
    assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0002));
    assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0010));
    assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0020));
    assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0030));
    assert!(layout.paint.prims.iter().any(|p| p.key.0 == 0x8100_0043));
    for slot in 0..4u32 {
        assert!(layout
            .paint
            .prims
            .iter()
            .any(|p| p.key.0 == 0x8100_0050 + slot));
    }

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
