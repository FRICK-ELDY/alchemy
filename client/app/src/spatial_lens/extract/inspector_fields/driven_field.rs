//! Read-only Driven field row rendering for Spatial Lens Inspector (s-884).
//!
//! Guarantees:
//! - Emits non-interactive (`binding_id = 0`) locked rows for `Canvas`-driven `BoxCollider`
//!   `Size` and `Offset` fields displaying the effective projected values and a `"Driven"` badge.
//! - Never emits hoverable or editable control bindings.
//!
//! Non-guarantees:
//! - Editable `PropertySchema` rows (see `schema_row` and `component_field`).

use super::super::super::glass::{control_payload, ACCENT, CHROME_FILL, MUTED};
use super::super::super::msdf::MSDF_ADVANCE_SCALE;
use super::super::super::property_schema::{SchemaLayoutMetrics, DEFAULT_LABEL_W};
use super::super::layout::{label_scale, layout_color, ROW_H};
use super::component_field::ComponentFieldRowCtx;
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

const AXIS_LABELS: [&str; 3] = ["X", "Y", "Z"];

/// Emit a read-only, locked (`binding_id = 0`) Vec3 row with a `"Driven"` badge (s-884).
pub(super) fn push_driven_f32x3_row(
    view: &mut AdaptedViewBuilder<'_>,
    m: &mut SchemaLayoutMetrics,
    ctx: &ComponentFieldRowCtx<'_>,
    xyz: [f32; 3],
) {
    let ry = m.start_y;
    if ry + ROW_H > ctx.clip_top && ry < ctx.clip_bottom {
        view.push_label_bound(
            0,
            LayoutRect::new(ctx.label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
            LabelText::Static(ctx.field.label),
            layout_color(MUTED),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );

        let badge_w = 46.0_f32.min((ctx.field_w * 0.35).max(36.0));
        let gap = 4.0;
        let values_x = ctx.field_x + badge_w + gap;
        let values_w = (ctx.field_w - badge_w - gap).max(60.0);

        // Locked "Driven" badge (binding_id = 0, non-interactive).
        view.push_rect_bound(
            0,
            LayoutRect::new(ctx.field_x, ry + 2.0, badge_w, ROW_H - 4.0),
            layout_color(CHROME_FILL),
            Some(control_payload()),
            Some(ACCENT.packed()),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(ctx.field_x + 4.0, ry + 5.0, (badge_w - 8.0).max(8.0), 14.0),
            LabelText::Static("Driven"),
            layout_color(ACCENT),
            label_scale(12.0),
            Some(MSDF_ADVANCE_SCALE),
        );

        let axis_gap = 4.0;
        let cell_w = ((values_w - axis_gap * 2.0) / 3.0).max(20.0);
        let tag_w = 12.0;
        for (axis, &val) in xyz.iter().enumerate() {
            let cx = values_x + (axis as f32) * (cell_w + axis_gap);
            view.push_rect_bound(
                0,
                LayoutRect::new(cx, ry + 2.0, cell_w, ROW_H - 4.0),
                layout_color(CHROME_FILL),
                None,
                Some(ctx.border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(cx + 3.0, ry + 5.0, tag_w, ROW_H - 10.0),
                LabelText::Static(AXIS_LABELS[axis]),
                layout_color(MUTED),
                label_scale(12.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            let num_w = (cell_w - tag_w - 4.0).max(8.0);
            view.push_direct_number(
                0,
                LayoutRect::new(cx + tag_w + 2.0, ry + 2.0, num_w, ROW_H - 4.0),
                layout_color(MUTED),
                f64::from(val),
                2,
            );
        }
    }
    m.start_y = ry + ROW_H;
}
