//! Spatial Lens Inspector right-pane Formula DSL text surface UI emission (s-912).
//!
//! Guarantees:
//! - Renders Formula DSL text box, line-numbered preview, structured error rows, and
//!   Apply / Revert buttons when a `FormulaRoot` entity is selected.
//! - Respects clip rect and returns scroll-independent total height delta.
//!
//! Non-guarantees:
//! - Syntax highlighting, scrolling within the text box, or multi-cursor editing.

#![forbid(unsafe_code)]

use std::sync::Arc;

use super::commit::FormulaApplyPhase;
use super::state::FormulaTextSurfaceState;
use crate::spatial_lens::binding::{
    action_binding, ACTION_FORMULA_APPLY, ACTION_FORMULA_REVERT, ACTION_FORMULA_TEXT_FOCUS,
    ACTION_FORMULA_TOGGLE_UNPACK,
};
use crate::spatial_lens::glass::{
    control_payload, GlassColor, ACCENT, CHROME_FILL, CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE,
    DANGER, FIELD_FOCUS, FIELD_IDLE, MUTED, ROW_SELECT, TEXT,
};
use crate::spatial_lens::msdf::MSDF_ADVANCE_SCALE;
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

const INSPECT_ACTION_FORMULA_TEXT_FOCUS: u32 = action_binding(ACTION_FORMULA_TEXT_FOCUS);
const INSPECT_ACTION_FORMULA_APPLY: u32 = action_binding(ACTION_FORMULA_APPLY);
const INSPECT_ACTION_FORMULA_REVERT: u32 = action_binding(ACTION_FORMULA_REVERT);
const INSPECT_ACTION_FORMULA_TOGGLE_UNPACK: u32 = action_binding(ACTION_FORMULA_TOGGLE_UNPACK);

#[inline]
fn layout_color(c: GlassColor) -> crate::system_ui::Color {
    crate::system_ui::Color::rgba(c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3])
}

#[inline]
fn label_scale(px: f32) -> f32 {
    (px / 12.0).max(0.5)
}

const CODE_LINE_H: f32 = 16.0;
const DIAG_LINE_H: f32 = 16.0;
const BTN_ROW_H: f32 = 24.0;

/// Emit the Formula DSL text surface card inside the Inspector right pane when `formula.root_entity_id`
/// matches `entity_id` (s-912). Returns the new `y` coordinate after emission.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_formula_text_section(
    view: &mut AdaptedViewBuilder<'_>,
    formula: &FormulaTextSurfaceState,
    entity_id: u32,
    read_only: bool,
    label_x: f32,
    content_w: f32,
    mut y: f32,
    clip_top: f32,
    clip_bottom: f32,
    hovered_binding: u32,
    border: u32,
) -> f32 {
    if formula.root_entity_id != Some(entity_id) {
        return y;
    }

    // Header bar: "Formula DSL" + status badge.
    let hdr_h = 22.0;
    if y + hdr_h > clip_top && y < clip_bottom {
        view.push_rect_bound(
            0,
            LayoutRect::new(label_x, y, content_w, hdr_h - 2.0),
            layout_color(CHROME_FILL),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(label_x + 6.0, y + 3.0, content_w * 0.5, 14.0),
            LabelText::Static("Formula DSL"),
            layout_color(ACCENT),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let badge = if read_only {
            "VIEW ONLY"
        } else if formula.is_applying() {
            "Applying..."
        } else if formula.remote_changed_while_dirty {
            "Remote Changed"
        } else if formula.dirty {
            "Modified"
        } else if matches!(formula.apply_phase, FormulaApplyPhase::Failed { .. }) {
            "Error"
        } else {
            "Synced"
        };
        let badge_color = if formula.remote_changed_while_dirty
            || matches!(formula.apply_phase, FormulaApplyPhase::Failed { .. })
        {
            DANGER
        } else if formula.dirty {
            ACCENT
        } else {
            MUTED
        };
        view.push_label_bound(
            0,
            LayoutRect::new(
                label_x + content_w * 0.5,
                y + 3.0,
                content_w * 0.5 - 6.0,
                14.0,
            ),
            LabelText::Static(badge),
            layout_color(badge_color),
            label_scale(12.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    }
    y += hdr_h;

    // Text editor box (click to focus keyboard editing; pre-cached lines = zero per-frame alloc).
    let cached_lines = formula.visible_code_lines();
    let line_count = cached_lines.len().max(2);
    let box_h = (line_count as f32) * CODE_LINE_H + 8.0;
    if y + box_h > clip_top && y < clip_bottom {
        let box_fill = if formula.editing {
            FIELD_FOCUS
        } else if hovered_binding == INSPECT_ACTION_FORMULA_TEXT_FOCUS && !read_only {
            CONTROL_HOT
        } else {
            FIELD_IDLE
        };
        let box_border = if formula.editing {
            ACCENT.packed()
        } else {
            border
        };
        view.push_rect_bound(
            if read_only {
                0
            } else {
                INSPECT_ACTION_FORMULA_TEXT_FOCUS
            },
            LayoutRect::new(label_x, y, content_w, box_h),
            layout_color(box_fill),
            Some(control_payload()),
            Some(box_border),
        );
        if cached_lines.is_empty() {
            let ly = y + 4.0;
            if ly + CODE_LINE_H > clip_top && ly < clip_bottom {
                view.push_label_bound(
                    0,
                    LayoutRect::new(label_x + 6.0, ly, (content_w - 12.0).max(16.0), 14.0),
                    LabelText::Static("// Empty Formula"),
                    layout_color(MUTED),
                    label_scale(12.0),
                    Some(MSDF_ADVANCE_SCALE),
                );
            }
        } else {
            for (idx, line) in cached_lines.iter().enumerate() {
                let ly = y + 4.0 + (idx as f32) * CODE_LINE_H;
                if ly + CODE_LINE_H > clip_top && ly < clip_bottom {
                    view.push_label_bound(
                        0,
                        LayoutRect::new(label_x + 6.0, ly, (content_w - 12.0).max(16.0), 14.0),
                        LabelText::Shared(Arc::clone(line)),
                        layout_color(TEXT),
                        label_scale(12.0),
                        Some(MSDF_ADVANCE_SCALE),
                    );
                }
            }
        }
    }
    y += box_h + 4.0;

    // Structured error rows (pre-cached line/column diagnostics; zero per-frame alloc).
    for text in formula.visible_diag_lines() {
        if y + DIAG_LINE_H > clip_top && y < clip_bottom {
            view.push_label_bound(
                0,
                LayoutRect::new(label_x + 4.0, y, (content_w - 8.0).max(16.0), 14.0),
                LabelText::Shared(Arc::clone(text)),
                layout_color(DANGER),
                label_scale(11.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
        y += DIAG_LINE_H;
    }

    // Action row: Apply / Revert / Pack-Unpack buttons (fail-closed disabled when read_only).
    if y + BTN_ROW_H > clip_top && y < clip_bottom {
        let gap = 6.0;
        let bw = ((content_w - gap * 2.0) / 3.0).max(28.0);
        let apply_binding = if read_only || formula.is_applying() {
            0
        } else {
            INSPECT_ACTION_FORMULA_APPLY
        };
        let revert_binding = if read_only || formula.is_applying() {
            0
        } else {
            INSPECT_ACTION_FORMULA_REVERT
        };
        let unpack_binding = if read_only {
            0
        } else {
            INSPECT_ACTION_FORMULA_TOGGLE_UNPACK
        };
        let apply_fill = if apply_binding == 0 {
            FIELD_IDLE
        } else if hovered_binding == INSPECT_ACTION_FORMULA_APPLY {
            CONTROL_HOT
        } else if formula.dirty {
            ROW_SELECT
        } else {
            CONTROL_IDLE
        };
        let revert_fill = if revert_binding == 0 {
            FIELD_IDLE
        } else if hovered_binding == INSPECT_ACTION_FORMULA_REVERT {
            CONTROL_DANGER
        } else {
            CONTROL_IDLE
        };
        let unpack_fill = if unpack_binding == 0 {
            FIELD_IDLE
        } else if hovered_binding == INSPECT_ACTION_FORMULA_TOGGLE_UNPACK {
            CONTROL_HOT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            apply_binding,
            LayoutRect::new(label_x, y, bw, BTN_ROW_H - 2.0),
            layout_color(apply_fill),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(label_x + 6.0, y + 4.0, (bw - 12.0).max(8.0), 14.0),
            LabelText::Static("Apply"),
            layout_color(if apply_binding == 0 { MUTED } else { TEXT }),
            label_scale(13.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let rx = label_x + bw + gap;
        view.push_rect_bound(
            revert_binding,
            LayoutRect::new(rx, y, bw, BTN_ROW_H - 2.0),
            layout_color(revert_fill),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(rx + 6.0, y + 4.0, (bw - 12.0).max(8.0), 14.0),
            LabelText::Static("Revert"),
            layout_color(if revert_binding == 0 { MUTED } else { TEXT }),
            label_scale(13.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let px = rx + bw + gap;
        view.push_rect_bound(
            unpack_binding,
            LayoutRect::new(px, y, bw, BTN_ROW_H - 2.0),
            layout_color(unpack_fill),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(px + 6.0, y + 4.0, (bw - 12.0).max(8.0), 14.0),
            LabelText::Static("Pack/Unpack"),
            layout_color(if unpack_binding == 0 { MUTED } else { TEXT }),
            label_scale(12.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    }
    y + BTN_ROW_H + 6.0
}
