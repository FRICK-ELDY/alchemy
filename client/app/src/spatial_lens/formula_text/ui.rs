//! Spatial Lens Formula DSL code editor UI emission: Inspector-embedded & Detached panel (s-912 / s-1061).
//!
//! Guarantees:
//! - Renders scrollable, syntax-highlighted Formula DSL code editor with clickable diagnostic
//!   jump rows and Apply / Revert / Pack-Unpack / Pop Out (Dock) controls.
//! - Detached mode packs a side-by-side spatial code editor board right next to the Inspector
//!   panel using the exact same `AdaptedViewBuilder` -> `pack_paint_to_gpu` -> `GpuPanelHeader`
//!   pipeline so Desktop and OpenXR rendering & picking stay identical.
//! - Respects `read_only` fail-closed on mutating buttons while allowing scrolling and viewing.
//!
//! Non-guarantees:
//! - Shader DSL completion catalog entries (populated in `s-1063`).

#![forbid(unsafe_code)]

use glam::{Mat4, Vec3};

use super::commit::FormulaApplyPhase;
use super::state::{CodeEditorDisplayMode, FormulaTextSurfaceState};
use crate::code_editor::{push_code_editor_view, CodeEditorBindings, CodeEditorLayoutParams};
use crate::spatial_lens::binding::{
    action_binding, formula_completion_binding, formula_diag_binding, formula_template_binding,
    ACTION_FORMULA_APPLY, ACTION_FORMULA_COMPLETION_TRIGGER, ACTION_FORMULA_REVERT,
    ACTION_FORMULA_SCROLL_DOWN, ACTION_FORMULA_SCROLL_LEFT, ACTION_FORMULA_SCROLL_RIGHT,
    ACTION_FORMULA_SCROLL_UP, ACTION_FORMULA_TEXT_FOCUS, ACTION_FORMULA_TOGGLE_DETACH,
    ACTION_FORMULA_TOGGLE_UNPACK,
};
use crate::spatial_lens::extract::SpatialLensState;
use crate::spatial_lens::glass::{
    control_payload, shell_payload, shell_rect_inset, GlassColor, ACCENT, CHROME_FILL,
    CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE, DANGER, FIELD_IDLE, MUTED, ROW_SELECT, SHELL_BORDER,
    SHELL_FILL, TEXT,
};
use crate::spatial_lens::msdf::MSDF_ADVANCE_SCALE;
use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::system_ui::paint::{pack_paint_to_gpu, AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

const INSPECT_ACTION_FORMULA_TEXT_FOCUS: u32 = action_binding(ACTION_FORMULA_TEXT_FOCUS);
const INSPECT_ACTION_FORMULA_APPLY: u32 = action_binding(ACTION_FORMULA_APPLY);
const INSPECT_ACTION_FORMULA_REVERT: u32 = action_binding(ACTION_FORMULA_REVERT);
const INSPECT_ACTION_FORMULA_TOGGLE_UNPACK: u32 = action_binding(ACTION_FORMULA_TOGGLE_UNPACK);
const INSPECT_ACTION_FORMULA_TOGGLE_DETACH: u32 = action_binding(ACTION_FORMULA_TOGGLE_DETACH);
const INSPECT_ACTION_FORMULA_SCROLL_UP: u32 = action_binding(ACTION_FORMULA_SCROLL_UP);
const INSPECT_ACTION_FORMULA_SCROLL_DOWN: u32 = action_binding(ACTION_FORMULA_SCROLL_DOWN);
const INSPECT_ACTION_FORMULA_SCROLL_LEFT: u32 = action_binding(ACTION_FORMULA_SCROLL_LEFT);
const INSPECT_ACTION_FORMULA_SCROLL_RIGHT: u32 = action_binding(ACTION_FORMULA_SCROLL_RIGHT);
const INSPECT_ACTION_FORMULA_COMPLETION_TRIGGER: u32 =
    action_binding(ACTION_FORMULA_COMPLETION_TRIGGER);

const EMBEDDED_VISIBLE_LINES: usize = 10;
const DETACHED_VISIBLE_LINES: usize = 18;
const DETACHED_VISIBLE_LINES_WITH_POPUP: usize = 14;
const BTN_ROW_H: f32 = 24.0;

/// Detached side-by-side code editor spatial panel dimensions.
pub const DETACHED_CODE_PANEL_WIDTH_PX: f32 = 640.0;
pub const DETACHED_CODE_PANEL_HEIGHT_PX: f32 = 520.0;
pub const DETACHED_CODE_PANEL_WIDTH_M: f32 = 1.28;
pub const DETACHED_CODE_PANEL_HEIGHT_M: f32 = 1.04;
const DETACHED_PANEL_GAP_M: f32 = 0.06;

#[inline]
fn layout_color(c: GlassColor) -> crate::system_ui::Color {
    crate::system_ui::Color::rgba(c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3])
}

#[inline]
fn label_scale(px: f32) -> f32 {
    (px / 12.0).max(0.5)
}

fn formula_editor_bindings() -> CodeEditorBindings {
    CodeEditorBindings {
        focus_binding: INSPECT_ACTION_FORMULA_TEXT_FOCUS,
        scroll_up_binding: INSPECT_ACTION_FORMULA_SCROLL_UP,
        scroll_down_binding: INSPECT_ACTION_FORMULA_SCROLL_DOWN,
        scroll_left_binding: INSPECT_ACTION_FORMULA_SCROLL_LEFT,
        scroll_right_binding: INSPECT_ACTION_FORMULA_SCROLL_RIGHT,
        diag_binding: formula_diag_binding,
        trigger_completion_binding: INSPECT_ACTION_FORMULA_COMPLETION_TRIGGER,
        completion_binding: formula_completion_binding,
        template_binding: formula_template_binding,
    }
}

fn status_badge(formula: &FormulaTextSurfaceState, read_only: bool) -> (&'static str, GlassColor) {
    let label = if read_only {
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
    let color = if formula.remote_changed_while_dirty
        || matches!(formula.apply_phase, FormulaApplyPhase::Failed { .. })
    {
        DANGER
    } else if formula.dirty {
        ACCENT
    } else {
        MUTED
    };
    (label, color)
}

/// Emit the Formula DSL text surface card inside the Inspector right pane when `formula.root_entity_id`
/// matches `entity_id` (s-912 / s-1061). Returns the new `y` coordinate after emission.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_formula_text_section(
    view: &mut AdaptedViewBuilder<'_>,
    formula: &mut FormulaTextSurfaceState,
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

    let detached = formula.display_mode == CodeEditorDisplayMode::Detached;
    let hdr_h = 24.0;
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
            LayoutRect::new(label_x + 6.0, y + 4.0, (content_w * 0.42).max(60.0), 14.0),
            LabelText::Static("Formula DSL"),
            layout_color(ACCENT),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let (badge, badge_color) = status_badge(formula, read_only);
        let pop_w = 68.0_f32.min((content_w * 0.30).max(48.0));
        let pop_x = label_x + content_w - pop_w - 2.0;
        let badge_x = label_x + (content_w * 0.44).max(64.0);
        let badge_w = (pop_x - badge_x - 4.0).max(20.0);
        view.push_label_bound(
            0,
            LayoutRect::new(badge_x, y + 4.0, badge_w, 14.0),
            LabelText::Static(badge),
            layout_color(badge_color),
            label_scale(11.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let pop_fill = if hovered_binding == INSPECT_ACTION_FORMULA_TOGGLE_DETACH {
            CONTROL_HOT
        } else if detached {
            ROW_SELECT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            INSPECT_ACTION_FORMULA_TOGGLE_DETACH,
            LayoutRect::new(pop_x, y + 2.0, pop_w, hdr_h - 6.0),
            layout_color(pop_fill),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(pop_x + 5.0, y + 4.0, (pop_w - 8.0).max(16.0), 13.0),
            LabelText::Static(if detached { "Dock" } else { "Pop Out" }),
            layout_color(TEXT),
            label_scale(11.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    }
    y += hdr_h;

    if detached {
        // Detached panel owns the full editor surface; keep Inspector concise.
        if y + 18.0 > clip_top && y < clip_bottom {
            view.push_label_bound(
                0,
                LayoutRect::new(label_x + 6.0, y + 2.0, (content_w - 12.0).max(20.0), 14.0),
                LabelText::Static("Open in side Code Editor panel"),
                layout_color(MUTED),
                label_scale(11.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
        return y + 22.0;
    }

    y = push_code_editor_view(
        view,
        &mut formula.editor,
        CodeEditorLayoutParams {
            x: label_x,
            y,
            width: content_w,
            visible_lines: EMBEDDED_VISIBLE_LINES,
            clip_top,
            clip_bottom,
            hovered_binding,
            border,
            read_only,
        },
        formula_editor_bindings(),
    );

    y = push_action_row(
        view,
        formula,
        read_only,
        label_x,
        content_w,
        y,
        clip_top,
        clip_bottom,
        hovered_binding,
        border,
    );
    y + 6.0
}

#[allow(clippy::too_many_arguments)]
fn push_action_row(
    view: &mut AdaptedViewBuilder<'_>,
    formula: &FormulaTextSurfaceState,
    read_only: bool,
    x: f32,
    w: f32,
    y: f32,
    clip_top: f32,
    clip_bottom: f32,
    hovered_binding: u32,
    border: u32,
) -> f32 {
    if y + BTN_ROW_H > clip_top && y < clip_bottom {
        let gap = 6.0;
        let bw = ((w - gap * 2.0) / 3.0).max(28.0);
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
            LayoutRect::new(x, y, bw, BTN_ROW_H - 2.0),
            layout_color(apply_fill),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(x + 6.0, y + 4.0, (bw - 12.0).max(8.0), 14.0),
            LabelText::Static("Apply"),
            layout_color(if apply_binding == 0 { MUTED } else { TEXT }),
            label_scale(13.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let rx = x + bw + gap;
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
    y + BTN_ROW_H
}

/// Pack the side-by-side Detached Code Editor spatial panel next to `state`'s Inspector board (s-1061).
pub(crate) fn pack_detached_code_editor_panel(
    state: &mut SpatialLensState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
    tier2: Option<(
        &mut alchemy_ui_text::Tier2Atlas,
        crate::spatial_lens::Tier2GpuSlot,
    )>,
) {
    out_headers.clear();
    out_prims.clear();
    if !state.visible || !state.formula_text.is_detached_visible() {
        return;
    }

    let w = DETACHED_CODE_PANEL_WIDTH_PX;
    let h = DETACHED_CODE_PANEL_HEIGHT_PX;
    let border = SHELL_BORDER.packed();
    let pad = 12.0;
    let hovered = state.hovered_binding;
    let read_only = state.read_only;

    let mut layout = std::mem::take(&mut state.pack_view);
    layout.clear();
    {
        let mut view = AdaptedViewBuilder::new(&mut layout);
        let shell = shell_rect_inset(w, h);
        view.push_rect_bound(
            0,
            LayoutRect::new(shell[0], shell[1], shell[2], shell[3]),
            layout_color(SHELL_FILL),
            Some(shell_payload(hovered != 0)),
            Some(border),
        );

        // Title bar
        let title_y = pad;
        let title_h = 28.0;
        view.push_rect_bound(
            0,
            LayoutRect::new(pad, title_y, w - 2.0 * pad, title_h),
            layout_color(CHROME_FILL),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(pad + 10.0, title_y + 6.0, 220.0, 16.0),
            LabelText::Static("Code Editor (Formula DSL)"),
            layout_color(ACCENT),
            label_scale(16.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let (badge, badge_color) = status_badge(&state.formula_text, read_only);
        view.push_label_bound(
            0,
            LayoutRect::new(pad + 240.0, title_y + 7.0, 180.0, 14.0),
            LabelText::Static(badge),
            layout_color(badge_color),
            label_scale(13.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let dock_w = 88.0;
        let dock_x = w - pad - dock_w - 4.0;
        let dock_fill = if hovered == INSPECT_ACTION_FORMULA_TOGGLE_DETACH {
            CONTROL_HOT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            INSPECT_ACTION_FORMULA_TOGGLE_DETACH,
            LayoutRect::new(dock_x, title_y + 3.0, dock_w, title_h - 6.0),
            layout_color(dock_fill),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(dock_x + 8.0, title_y + 6.0, dock_w - 16.0, 14.0),
            LabelText::Static("Dock Panel"),
            layout_color(TEXT),
            label_scale(12.0),
            Some(MSDF_ADVANCE_SCALE),
        );

        let body_y = title_y + title_h + 6.0;
        let content_w = w - 2.0 * pad;
        let visible_lines = if state.formula_text.editor.completion.open {
            DETACHED_VISIBLE_LINES_WITH_POPUP
        } else {
            DETACHED_VISIBLE_LINES
        };
        let next_y = push_code_editor_view(
            &mut view,
            &mut state.formula_text.editor,
            CodeEditorLayoutParams {
                x: pad,
                y: body_y,
                width: content_w,
                visible_lines,
                clip_top: body_y,
                clip_bottom: h - pad - BTN_ROW_H - 8.0,
                hovered_binding: hovered,
                border,
                read_only,
            },
            formula_editor_bindings(),
        );
        let footer_y = next_y.min(h - pad - BTN_ROW_H);
        let _ = push_action_row(
            &mut view,
            &state.formula_text,
            read_only,
            pad,
            content_w,
            footer_y,
            0.0,
            h,
            hovered,
            border,
        );
    }

    let mut spans = std::mem::take(&mut state.pack_spans);
    spans.clear();
    pack_paint_to_gpu(&layout, w, h, 0, out_prims, &mut spans, tier2);
    state.pack_view = layout;
    state.pack_spans = spans;

    let side_offset_m = (state.width_m + DETACHED_CODE_PANEL_WIDTH_M) * 0.5 + DETACHED_PANEL_GAP_M;
    let detached_world =
        state.world_matrix * Mat4::from_translation(Vec3::new(side_offset_m, 0.0, 0.0));
    out_headers.push(GpuPanelHeader {
        world_matrix: detached_world.to_cols_array_2d(),
        dimensions: [
            w,
            h,
            DETACHED_CODE_PANEL_WIDTH_M,
            DETACHED_CODE_PANEL_HEIGHT_M,
        ],
        prim_start_index: 0,
        prim_count: out_prims.len() as u32,
        lod_level: state.lod_level,
        _pad: 0,
    });
}
