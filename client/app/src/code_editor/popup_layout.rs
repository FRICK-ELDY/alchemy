//! Completion popup and starter-template strip emission into `AdaptedViewBuilder` (s-1062).
//!
//! Guarantees:
//! - Pure Rust (`#![forbid(unsafe_code)]`, zero external crates).
//! - Renders clickable `NodeCatalog` completion rows using cached `Arc<str>` labels (0 alloc on
//!   steady frames) and static starter-template buttons when `!read_only`.
//!
//! Non-guarantees:
//! - Input event delivery or network Apply (handled by `CodeEditorState` / `formula_text`).

#![forbid(unsafe_code)]

use std::sync::Arc;

use alchemy_shared_sim::dsl_templates;

use super::completion::domain_for_language;
use super::input::CodeEditorState;
use super::layout::{CodeEditorBindings, CodeEditorLayoutParams};
use crate::spatial_lens::glass::{
    control_payload, GlassColor, ACCENT, CHROME_FILL, CONTROL_HOT, CONTROL_IDLE, FIELD_IDLE, MUTED,
    ROW_SELECT, TEXT,
};
use crate::spatial_lens::msdf::MSDF_ADVANCE_SCALE;
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

const POPUP_ROW_H: f32 = 17.0;
const TEMPLATE_BAR_H: f32 = 20.0;

#[inline]
fn layout_color(c: GlassColor) -> crate::system_ui::Color {
    crate::system_ui::Color::rgba(c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3])
}

#[inline]
fn label_scale(px: f32) -> f32 {
    (px / 12.0).max(0.5)
}

/// Emit the inline `NodeCatalog` completion popup list when `editor.completion.open` is true.
pub(super) fn push_completion_popup(
    view: &mut AdaptedViewBuilder<'_>,
    editor: &CodeEditorState,
    params: CodeEditorLayoutParams,
    bindings: CodeEditorBindings,
    mut y: f32,
) -> f32 {
    if !editor.completion.open || params.read_only {
        return y;
    }
    let labels = editor.completion.cached_labels();
    if labels.is_empty() {
        return y;
    }
    for (idx, label) in labels.iter().enumerate() {
        if y + POPUP_ROW_H > params.clip_top && y < params.clip_bottom {
            let b_id = (bindings.completion_binding)(idx);
            let is_selected = idx == editor.completion.selected;
            let hovered = b_id != 0 && params.hovered_binding == b_id;
            let fill = if hovered {
                CONTROL_HOT
            } else if is_selected {
                ROW_SELECT
            } else {
                CHROME_FILL
            };
            let border = if is_selected {
                ACCENT.packed()
            } else {
                params.border
            };
            view.push_rect_bound(
                b_id,
                LayoutRect::new(params.x, y, params.width, POPUP_ROW_H - 1.0),
                layout_color(fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(
                    params.x + 6.0,
                    y + 1.0,
                    (params.width - 12.0).max(16.0),
                    14.0,
                ),
                LabelText::Shared(Arc::clone(label)),
                layout_color(if is_selected { ACCENT } else { TEXT }),
                label_scale(11.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
        y += POPUP_ROW_H;
    }
    y + 2.0
}

/// Emit a compact bar with the `Compl` trigger button and domain starter-template buttons.
pub(super) fn push_template_bar(
    view: &mut AdaptedViewBuilder<'_>,
    editor: &CodeEditorState,
    params: CodeEditorLayoutParams,
    bindings: CodeEditorBindings,
    y: f32,
) -> f32 {
    let templates = dsl_templates(domain_for_language(editor.language));
    let has_trigger = bindings.trigger_completion_binding != 0;
    if templates.is_empty() && !has_trigger {
        return y;
    }
    if y + TEMPLATE_BAR_H > params.clip_top && y < params.clip_bottom {
        let count = templates.len() + usize::from(has_trigger);
        let gap = 4.0;
        let btn_w =
            ((params.width - gap * (count.saturating_sub(1) as f32)) / (count as f32)).max(36.0);
        let mut col = 0usize;

        if has_trigger {
            let bx = params.x + (col as f32) * (btn_w + gap);
            let b_id = if params.read_only {
                0
            } else {
                bindings.trigger_completion_binding
            };
            let fill = if b_id == 0 {
                FIELD_IDLE
            } else if params.hovered_binding == b_id {
                CONTROL_HOT
            } else if editor.completion.open {
                ROW_SELECT
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                b_id,
                LayoutRect::new(bx, y, btn_w, TEMPLATE_BAR_H - 1.0),
                layout_color(fill),
                Some(control_payload()),
                Some(params.border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(bx + 4.0, y + 3.0, (btn_w - 8.0).max(12.0), 13.0),
                LabelText::Static("Compl"),
                layout_color(if b_id == 0 { MUTED } else { ACCENT }),
                label_scale(10.5),
                Some(MSDF_ADVANCE_SCALE),
            );
            col += 1;
        }

        for (idx, tpl) in templates.iter().enumerate() {
            let bx = params.x + (col as f32) * (btn_w + gap);
            let b_id = if params.read_only {
                0
            } else {
                (bindings.template_binding)(idx)
            };
            let fill = if b_id == 0 {
                FIELD_IDLE
            } else if params.hovered_binding == b_id {
                CONTROL_HOT
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                b_id,
                LayoutRect::new(bx, y, btn_w, TEMPLATE_BAR_H - 1.0),
                layout_color(fill),
                Some(control_payload()),
                Some(params.border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(bx + 4.0, y + 3.0, (btn_w - 8.0).max(12.0), 13.0),
                LabelText::Static(tpl.title),
                layout_color(if b_id == 0 { MUTED } else { TEXT }),
                label_scale(10.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            col += 1;
        }
    }
    y + TEMPLATE_BAR_H + 3.0
}
