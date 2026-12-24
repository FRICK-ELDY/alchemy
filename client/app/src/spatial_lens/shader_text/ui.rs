//! Spatial Lens Shader DSL code editor UI emission: Inspector-embedded & Detached panel (s-1051 / s-1063).
//!
//! Guarantees:
//! - Renders scrollable, syntax-highlighted Shader DSL code editor with clickable diagnostic
//!   jump rows, `NodeCatalog` (`NodeDomain::Shader`) completion popup & template toolbar,
//!   and Apply / Revert / lilToon / PBS template / Pop Out (Dock) controls.
//! - Detached mode packs a side-by-side spatial code editor board right next to the Inspector
//!   panel using the same `AdaptedViewBuilder` -> `pack_paint_to_gpu` -> `GpuPanelHeader` pipeline
//!   so Desktop and OpenXR rendering & picking stay identical.
//! - Respects `read_only` fail-closed on mutating buttons while allowing scrolling and viewing.
//!
//! Non-guarantees:
//! - Live GPU WGSL shader preview inside the text editor panel.

#![forbid(unsafe_code)]

use glam::{Mat4, Vec3};

use super::commit::ShaderApplyPhase;
use super::state::{ShaderEditorDisplayMode, ShaderTextSurfaceState};
use crate::code_editor::{push_code_editor_view, CodeEditorBindings, CodeEditorLayoutParams};
use crate::spatial_lens::binding::{
    action_binding, shader_completion_binding, shader_diag_binding, shader_template_binding,
    ACTION_SHADER_APPLY, ACTION_SHADER_COMPLETION_TRIGGER, ACTION_SHADER_REVERT,
    ACTION_SHADER_SCROLL_DOWN, ACTION_SHADER_SCROLL_LEFT, ACTION_SHADER_SCROLL_RIGHT,
    ACTION_SHADER_SCROLL_UP, ACTION_SHADER_TEMPLATE_LILTOON, ACTION_SHADER_TEMPLATE_PBS,
    ACTION_SHADER_TEXT_FOCUS, ACTION_SHADER_TOGGLE_DETACH,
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

const INSPECT_ACTION_SHADER_TEXT_FOCUS: u32 = action_binding(ACTION_SHADER_TEXT_FOCUS);
const INSPECT_ACTION_SHADER_APPLY: u32 = action_binding(ACTION_SHADER_APPLY);
const INSPECT_ACTION_SHADER_REVERT: u32 = action_binding(ACTION_SHADER_REVERT);
const INSPECT_ACTION_SHADER_TEMPLATE_LILTOON: u32 = action_binding(ACTION_SHADER_TEMPLATE_LILTOON);
const INSPECT_ACTION_SHADER_TEMPLATE_PBS: u32 = action_binding(ACTION_SHADER_TEMPLATE_PBS);
const INSPECT_ACTION_SHADER_TOGGLE_DETACH: u32 = action_binding(ACTION_SHADER_TOGGLE_DETACH);
const INSPECT_ACTION_SHADER_SCROLL_UP: u32 = action_binding(ACTION_SHADER_SCROLL_UP);
const INSPECT_ACTION_SHADER_SCROLL_DOWN: u32 = action_binding(ACTION_SHADER_SCROLL_DOWN);
const INSPECT_ACTION_SHADER_SCROLL_LEFT: u32 = action_binding(ACTION_SHADER_SCROLL_LEFT);
const INSPECT_ACTION_SHADER_SCROLL_RIGHT: u32 = action_binding(ACTION_SHADER_SCROLL_RIGHT);
const INSPECT_ACTION_SHADER_COMPLETION_TRIGGER: u32 =
    action_binding(ACTION_SHADER_COMPLETION_TRIGGER);

const EMBEDDED_VISIBLE_LINES: usize = 10;
const DETACHED_VISIBLE_LINES: usize = 18;
const DETACHED_VISIBLE_LINES_WITH_POPUP: usize = 14;
const BTN_ROW_H: f32 = 24.0;

const DETACHED_CODE_PANEL_WIDTH_PX: f32 = 640.0;
const DETACHED_CODE_PANEL_HEIGHT_PX: f32 = 520.0;
const DETACHED_CODE_PANEL_WIDTH_M: f32 = 1.28;
const DETACHED_CODE_PANEL_HEIGHT_M: f32 = 1.04;
const DETACHED_PANEL_GAP_M: f32 = 0.06;

#[inline]
fn layout_color(c: GlassColor) -> crate::system_ui::Color {
    crate::system_ui::Color::rgba(c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3])
}

#[inline]
fn label_scale(px: f32) -> f32 {
    (px / 12.0).max(0.5)
}

fn shader_editor_bindings() -> CodeEditorBindings {
    CodeEditorBindings {
        focus_binding: INSPECT_ACTION_SHADER_TEXT_FOCUS,
        scroll_up_binding: INSPECT_ACTION_SHADER_SCROLL_UP,
        scroll_down_binding: INSPECT_ACTION_SHADER_SCROLL_DOWN,
        scroll_left_binding: INSPECT_ACTION_SHADER_SCROLL_LEFT,
        scroll_right_binding: INSPECT_ACTION_SHADER_SCROLL_RIGHT,
        diag_binding: shader_diag_binding,
        trigger_completion_binding: INSPECT_ACTION_SHADER_COMPLETION_TRIGGER,
        completion_binding: shader_completion_binding,
        template_binding: shader_template_binding,
    }
}

fn status_badge(shader: &ShaderTextSurfaceState, read_only: bool) -> (&'static str, GlassColor) {
    let label = if read_only {
        "VIEW ONLY"
    } else if shader.is_applying() {
        "Applying..."
    } else if shader.remote_changed_while_dirty {
        "Remote Changed"
    } else if shader.dirty {
        "Modified"
    } else if matches!(shader.apply_phase, ShaderApplyPhase::Failed { .. }) {
        "Error"
    } else {
        "Synced"
    };
    let color = if shader.remote_changed_while_dirty
        || matches!(shader.apply_phase, ShaderApplyPhase::Failed { .. })
    {
        DANGER
    } else if shader.dirty {
        ACCENT
    } else {
        MUTED
    };
    (label, color)
}

/// Emit the Shader DSL text surface card inside the Inspector right pane when `shader.root_entity_id`
/// matches `entity_id` (s-1051). Returns the new `y` coordinate after emission.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_shader_text_section(
    view: &mut AdaptedViewBuilder<'_>,
    shader: &mut ShaderTextSurfaceState,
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
    if shader.root_entity_id != Some(entity_id) {
        return y;
    }

    let detached = shader.display_mode == ShaderEditorDisplayMode::Detached;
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
            LabelText::Static("Shader DSL"),
            layout_color(ACCENT),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let (badge, badge_color) = status_badge(shader, read_only);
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
        let pop_fill = if hovered_binding == INSPECT_ACTION_SHADER_TOGGLE_DETACH {
            CONTROL_HOT
        } else if detached {
            ROW_SELECT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            INSPECT_ACTION_SHADER_TOGGLE_DETACH,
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
        if y + 18.0 > clip_top && y < clip_bottom {
            view.push_label_bound(
                0,
                LayoutRect::new(label_x + 6.0, y + 2.0, (content_w - 12.0).max(20.0), 14.0),
                LabelText::Static("Open in side Shader Code Editor panel"),
                layout_color(MUTED),
                label_scale(11.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
        return y + 22.0;
    }

    y = push_code_editor_view(
        view,
        &mut shader.editor,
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
        shader_editor_bindings(),
    );

    y = push_action_row(
        view,
        shader,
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
    shader: &ShaderTextSurfaceState,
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
        let gap = 5.0;
        let bw = ((w - gap * 3.0) / 4.0).max(24.0);
        let disabled = read_only || shader.is_applying();
        let buttons = [
            (
                if disabled {
                    0
                } else {
                    INSPECT_ACTION_SHADER_APPLY
                },
                "Apply",
                false,
                shader.dirty,
            ),
            (
                if disabled {
                    0
                } else {
                    INSPECT_ACTION_SHADER_REVERT
                },
                "Revert",
                true,
                false,
            ),
            (
                if disabled {
                    0
                } else {
                    INSPECT_ACTION_SHADER_TEMPLATE_LILTOON
                },
                "lilToon",
                false,
                false,
            ),
            (
                if disabled {
                    0
                } else {
                    INSPECT_ACTION_SHADER_TEMPLATE_PBS
                },
                "PBS",
                false,
                false,
            ),
        ];

        for (i, &(binding, label, is_danger, highlight)) in buttons.iter().enumerate() {
            let bx = x + (i as f32) * (bw + gap);
            let fill = if binding == 0 {
                FIELD_IDLE
            } else if hovered_binding == binding {
                if is_danger {
                    CONTROL_DANGER
                } else {
                    CONTROL_HOT
                }
            } else if highlight {
                ROW_SELECT
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                binding,
                LayoutRect::new(bx, y, bw, BTN_ROW_H - 2.0),
                layout_color(fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(bx + 4.0, y + 4.0, (bw - 8.0).max(8.0), 14.0),
                LabelText::Static(label),
                layout_color(if binding == 0 { MUTED } else { TEXT }),
                label_scale(12.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
    }
    y + BTN_ROW_H
}

/// Pack the side-by-side Detached Shader Code Editor spatial panel next to `state`'s Inspector board (s-1051).
pub(crate) fn pack_detached_shader_code_editor_panel(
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
    if !state.visible || !state.shader_text.is_detached_visible() {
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
            LabelText::Static("Code Editor (Shader DSL)"),
            layout_color(ACCENT),
            label_scale(16.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let (badge, badge_color) = status_badge(&state.shader_text, read_only);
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
        let dock_fill = if hovered == INSPECT_ACTION_SHADER_TOGGLE_DETACH {
            CONTROL_HOT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            INSPECT_ACTION_SHADER_TOGGLE_DETACH,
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
        let visible_lines = if state.shader_text.editor.completion.open {
            DETACHED_VISIBLE_LINES_WITH_POPUP
        } else {
            DETACHED_VISIBLE_LINES
        };
        let next_y = push_code_editor_view(
            &mut view,
            &mut state.shader_text.editor,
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
            shader_editor_bindings(),
        );
        let footer_y = next_y.min(h - pad - BTN_ROW_H);
        let _ = push_action_row(
            &mut view,
            &state.shader_text,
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
