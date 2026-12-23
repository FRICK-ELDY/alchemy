//! Syntax-highlighted scrollable code editor layout emission into `AdaptedViewBuilder` (s-1061).
//!
//! Guarantees:
//! - Pure Rust (`#![forbid(unsafe_code)]`), zero external crates.
//! - Renders line-number gutter, syntax-highlighted token spans, active-line & error-line
//!   backgrounds, selection ranges, caret indicator, scroll controls, and clickable diagnostic rows.
//! - Steady-state frames with unchanged buffer reuse cached `Arc<str>` gutter labels and
//!   in-viewport token spans with zero heap allocation (only spans straddling horizontal clip edges
//!   slice into a short string).
//!
//! Non-guarantees:
//! - GPU primitive upload or windowing event delivery.

#![forbid(unsafe_code)]

use std::sync::Arc;

use super::highlight::token_color;
use super::input::{
    CodeEditorState, DEFAULT_BOX_PAD_PX, DEFAULT_CHAR_WIDTH_PX, DEFAULT_LINE_HEIGHT_PX,
};
use crate::spatial_lens::glass::{
    control_payload, GlassColor, ACCENT, CHROME_FILL, CONTROL_HOT, CONTROL_IDLE, DANGER,
    FIELD_FOCUS, FIELD_IDLE, FIELD_SELECT, MUTED, ROW_SELECT, TEXT,
};
use crate::spatial_lens::msdf::MSDF_ADVANCE_SCALE;
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

const DIAG_LINE_H: f32 = 17.0;
const SCROLL_BAR_H: f32 = 18.0;

const ERROR_LINE_BG: GlassColor = GlassColor::new(0.45, 0.12, 0.14, 0.42);
const ACTIVE_LINE_BG: GlassColor = GlassColor::new(0.22, 0.28, 0.36, 0.45);
const GUTTER_BG: GlassColor = GlassColor::new(0.08, 0.10, 0.13, 0.92);

/// Binding IDs wired by the host panel for code editor interactions.
#[derive(Clone, Copy, Debug)]
pub struct CodeEditorBindings {
    pub focus_binding: u32,
    pub scroll_up_binding: u32,
    pub scroll_down_binding: u32,
    pub scroll_left_binding: u32,
    pub scroll_right_binding: u32,
    /// Optional function producing the binding ID for clickable diagnostic row `index`.
    pub diag_binding: fn(usize) -> u32,
    /// Optional binding ID for triggering `NodeCatalog` completion popup (s-1062).
    pub trigger_completion_binding: u32,
    /// Optional function producing the binding ID for clickable completion row `index` (s-1062).
    pub completion_binding: fn(usize) -> u32,
    /// Optional function producing the binding ID for starter template button `index` (s-1062).
    pub template_binding: fn(usize) -> u32,
}

/// Geometry and styling parameters for [`push_code_editor_view`].
#[derive(Clone, Copy, Debug)]
pub struct CodeEditorLayoutParams {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub visible_lines: usize,
    pub clip_top: f32,
    pub clip_bottom: f32,
    pub hovered_binding: u32,
    pub border: u32,
    pub read_only: bool,
}

#[inline]
fn layout_color(c: GlassColor) -> crate::system_ui::Color {
    crate::system_ui::Color::rgba(c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3])
}

#[inline]
fn label_scale(px: f32) -> f32 {
    (px / 12.0).max(0.5)
}

/// Emit the scrollable, syntax-highlighted code editor and clickable diagnostics into `view`.
///
/// Updates `editor.viewport` visible dimensions and `editor.last_box_rect`, syncs the
/// highlight cache (zero alloc when unchanged), and returns the new `y` coordinate below the widget.
pub fn push_code_editor_view(
    view: &mut AdaptedViewBuilder<'_>,
    editor: &mut CodeEditorState,
    params: CodeEditorLayoutParams,
    bindings: CodeEditorBindings,
) -> f32 {
    let vis_lines = params.visible_lines.max(4);
    let line_h = DEFAULT_LINE_HEIGHT_PX;
    let char_w = DEFAULT_CHAR_WIDTH_PX;
    let gutter_w = editor.viewport.gutter_width_px;
    let text_area_w = (params.width - gutter_w - 14.0).max(32.0);
    let vis_cols = ((text_area_w / char_w).floor() as usize).max(8);

    editor.viewport.visible_lines = vis_lines;
    editor.viewport.visible_cols = vis_cols;
    editor.viewport.line_height_px = line_h;
    editor.viewport.char_width_px = char_w;
    let _ = editor.sync_highlight_cache();
    let total_lines = editor.buffer.line_count();
    let max_cols = editor.highlight_cache.max_line_chars();
    editor.viewport.clamp(total_lines, max_cols);

    let mut y = params.y;
    let box_h = (vis_lines as f32) * line_h + DEFAULT_BOX_PAD_PX * 2.0;
    editor.last_box_rect = [params.x, y, params.width, box_h];
    let vis_top = y.max(params.clip_top);
    let vis_bot = (y + box_h).min(params.clip_bottom);
    editor.last_visible_rect = if vis_bot > vis_top {
        [params.x, vis_top, params.width, vis_bot - vis_top]
    } else {
        [params.x, vis_top, 0.0, 0.0]
    };

    let scroll_line = editor.viewport.scroll_line;
    let scroll_col = editor.viewport.scroll_col;
    let (caret_line, caret_col) = editor.buffer.caret_line_col();
    let selection = editor.buffer.selection_line_cols();

    if y + box_h > params.clip_top && y < params.clip_bottom {
        let box_fill = if editor.editing {
            FIELD_FOCUS
        } else if bindings.focus_binding != 0
            && params.hovered_binding == bindings.focus_binding
            && !params.read_only
        {
            CONTROL_HOT
        } else {
            FIELD_IDLE
        };
        let box_border = if editor.editing {
            ACCENT.packed()
        } else {
            params.border
        };
        view.push_rect_bound(
            if params.read_only {
                0
            } else {
                bindings.focus_binding
            },
            LayoutRect::new(params.x, y, params.width, box_h),
            layout_color(box_fill),
            Some(control_payload()),
            Some(box_border),
        );
        // Line-number gutter background
        view.push_rect_bound(
            0,
            LayoutRect::new(params.x + 1.0, y + 1.0, gutter_w, (box_h - 2.0).max(1.0)),
            layout_color(GUTTER_BG),
            None,
            None,
        );

        let text_x0 = params.x + gutter_w + 6.0;
        let cached_lines = editor.highlight_cache.lines();

        if editor.text().is_empty() && !editor.editing {
            let ly = y + DEFAULT_BOX_PAD_PX;
            if ly + line_h > params.clip_top && ly < params.clip_bottom {
                view.push_label_bound(
                    0,
                    LayoutRect::new(text_x0, ly, text_area_w, 14.0),
                    LabelText::Static("// Empty DSL"),
                    layout_color(MUTED),
                    label_scale(12.0),
                    Some(MSDF_ADVANCE_SCALE),
                );
            }
        } else {
            let end_line = (scroll_line + vis_lines).min(cached_lines.len());
            for (row_offset, line_idx) in (scroll_line..end_line).enumerate() {
                let ly = y + DEFAULT_BOX_PAD_PX + (row_offset as f32) * line_h;
                if ly + line_h <= params.clip_top || ly >= params.clip_bottom {
                    continue;
                }
                let is_error = editor.has_error_on_line(line_idx + 1);
                let is_caret_line = editor.editing && line_idx == caret_line;
                if is_error {
                    view.push_rect_bound(
                        0,
                        LayoutRect::new(params.x + gutter_w + 2.0, ly, text_area_w + 8.0, line_h),
                        layout_color(ERROR_LINE_BG),
                        None,
                        None,
                    );
                } else if is_caret_line {
                    view.push_rect_bound(
                        0,
                        LayoutRect::new(params.x + gutter_w + 2.0, ly, text_area_w + 8.0, line_h),
                        layout_color(ACTIVE_LINE_BG),
                        None,
                        None,
                    );
                }

                // Selection highlight on this line
                if let Some(((sl, sc), (el, ec))) = selection {
                    if line_idx >= sl && line_idx <= el {
                        let line_len = cached_lines[line_idx].char_len;
                        let sel_start = if line_idx == sl { sc } else { 0 };
                        let sel_end = if line_idx == el {
                            ec
                        } else {
                            line_len.max(sel_start + 1)
                        };
                        let vis_start = sel_start.max(scroll_col);
                        let vis_end = sel_end.min(scroll_col + vis_cols);
                        if vis_end > vis_start {
                            let sx = text_x0 + ((vis_start - scroll_col) as f32) * char_w;
                            let sw = ((vis_end - vis_start) as f32) * char_w;
                            view.push_rect_bound(
                                0,
                                LayoutRect::new(sx, ly, sw, line_h),
                                layout_color(FIELD_SELECT),
                                None,
                                None,
                            );
                        }
                    }
                }

                // Gutter line number (cached Arc<str>, 0 alloc)
                let cached = &cached_lines[line_idx];
                let gutter_color = if is_error {
                    DANGER
                } else if is_caret_line {
                    ACCENT
                } else {
                    MUTED
                };
                view.push_label_bound(
                    0,
                    LayoutRect::new(params.x + 3.0, ly + 1.0, gutter_w - 6.0, 14.0),
                    LabelText::Shared(Arc::clone(&cached.gutter_label)),
                    layout_color(gutter_color),
                    label_scale(11.0),
                    Some(MSDF_ADVANCE_SCALE),
                );

                // Syntax-highlighted tokens clipped to horizontal viewport `[scroll_col, scroll_col + vis_cols)`
                let col_max = scroll_col + vis_cols;
                for span in &cached.spans {
                    if span.end_col <= scroll_col || span.start_col >= col_max {
                        continue;
                    }
                    let vis_start = span.start_col.max(scroll_col);
                    let vis_end = span.end_col.min(col_max);
                    let sx = text_x0 + ((vis_start - scroll_col) as f32) * char_w;
                    let sw = (((vis_end - vis_start) as f32) * char_w + 4.0).min(text_area_w);
                    let label = if vis_start == span.start_col && vis_end == span.end_col {
                        LabelText::Shared(Arc::clone(&span.text))
                    } else {
                        let skip = vis_start - span.start_col;
                        let take = vis_end - vis_start;
                        let sliced: String = span.text.chars().skip(skip).take(take).collect();
                        LabelText::Shared(Arc::<str>::from(sliced))
                    };
                    view.push_label_bound(
                        0,
                        LayoutRect::new(sx, ly + 1.0, sw, 14.0),
                        label,
                        layout_color(token_color(span.kind)),
                        label_scale(12.0),
                        Some(MSDF_ADVANCE_SCALE),
                    );
                }

                // Caret bar
                if is_caret_line && caret_col >= scroll_col && caret_col <= col_max {
                    let cx = text_x0 + ((caret_col - scroll_col) as f32) * char_w;
                    view.push_rect_bound(
                        0,
                        LayoutRect::new(cx, ly + 1.0, 2.0, line_h - 2.0),
                        layout_color(ACCENT),
                        None,
                        None,
                    );
                }
            }
        }
    }
    y += box_h + 3.0;

    // Compact scroll control strip when vertical or horizontal overflow exists
    let needs_vscroll = total_lines > vis_lines;
    let needs_hscroll = max_cols > vis_cols;
    if needs_vscroll || needs_hscroll {
        if y + SCROLL_BAR_H > params.clip_top && y < params.clip_bottom {
            push_scroll_controls(view, params, bindings, y, needs_vscroll, needs_hscroll);
        }
        y += SCROLL_BAR_H + 3.0;
    }

    // Inline completion popup + template insertion bar (s-1062)
    y = super::popup_layout::push_completion_popup(view, editor, params, bindings, y);
    y = super::popup_layout::push_template_bar(view, editor, params, bindings, y);

    // Clickable structured diagnostics list (click jumps caret + scroll to L{line}:C{col})
    for (idx, text) in editor.cached_diag_labels().iter().enumerate() {
        if y + DIAG_LINE_H > params.clip_top && y < params.clip_bottom {
            let b_id = (bindings.diag_binding)(idx);
            let hovered = b_id != 0 && params.hovered_binding == b_id;
            if b_id != 0 {
                let row_fill = if hovered { ROW_SELECT } else { CHROME_FILL };
                view.push_rect_bound(
                    b_id,
                    LayoutRect::new(params.x, y, params.width, DIAG_LINE_H - 1.0),
                    layout_color(row_fill),
                    Some(control_payload()),
                    Some(DANGER.packed()),
                );
            }
            view.push_label_bound(
                0,
                LayoutRect::new(
                    params.x + 5.0,
                    y + 1.0,
                    (params.width - 10.0).max(16.0),
                    14.0,
                ),
                LabelText::Shared(Arc::clone(text)),
                layout_color(DANGER),
                label_scale(11.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
        y += DIAG_LINE_H;
    }

    y
}

fn push_scroll_controls(
    view: &mut AdaptedViewBuilder<'_>,
    params: CodeEditorLayoutParams,
    bindings: CodeEditorBindings,
    y: f32,
    needs_vscroll: bool,
    needs_hscroll: bool,
) {
    let gap = 4.0;
    let btn_w = ((params.width - gap * 3.0) / 4.0).max(24.0);
    let buttons = [
        (bindings.scroll_up_binding, "Up", needs_vscroll),
        (bindings.scroll_down_binding, "Dn", needs_vscroll),
        (bindings.scroll_left_binding, "<-", needs_hscroll),
        (bindings.scroll_right_binding, "->", needs_hscroll),
    ];
    for (idx, (b_id, lbl, enabled)) in buttons.into_iter().enumerate() {
        let bx = params.x + (idx as f32) * (btn_w + gap);
        let active_binding = if enabled { b_id } else { 0 };
        let fill = if active_binding == 0 {
            FIELD_IDLE
        } else if params.hovered_binding == active_binding {
            CONTROL_HOT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            active_binding,
            LayoutRect::new(bx, y, btn_w, SCROLL_BAR_H - 1.0),
            layout_color(fill),
            Some(control_payload()),
            Some(params.border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(bx + 6.0, y + 2.0, (btn_w - 10.0).max(8.0), 13.0),
            LabelText::Static(lbl),
            layout_color(if active_binding == 0 { MUTED } else { TEXT }),
            label_scale(11.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    }
}
