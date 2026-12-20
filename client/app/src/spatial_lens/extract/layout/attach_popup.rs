//! Hierarchical `category_path` Attach browser popup emitter (s-716 / s-771).
//!
//! Guarantees:
//! - When `breadcrumb` is `Some` (non-root level), emits a display-only breadcrumb row
//!   (`binding = 0`, non-clickable) followed by the single-step back button
//!   (`INSPECT_ACTION_ATTACH_BROWSER_BACK`).
//! - Ordering for mixed levels is strictly direct subcategories first (capped to 16 via 4-bit
//!   `sub_slot`) followed by direct [`alchemy_shared_sim::ComponentSpec`] rows.
//! - Zero per-frame heap allocations (`Arc::clone` + `LabelText::Static`).
//!
//! Non-guarantees: attach action dispatch or browser path mutation (see `state`).

use std::sync::Arc;

use alchemy_shared_sim::CategoryPathChildren;

use super::super::super::binding::{attach_category_binding, attach_kind_binding};
use super::super::super::glass::{
    card_payload, control_payload, ACCENT, CHROME_FILL, CONTROL_HOT, CONTROL_IDLE, MUTED, TEXT,
};
use super::super::super::msdf::MSDF_ADVANCE_SCALE;
use super::super::bindings::{
    attach_browser_back_label, attach_browser_subcategories_capped,
    INSPECT_ACTION_ATTACH_BROWSER_BACK, INSPECT_ACTION_ATTACH_MENU_BG,
};
use super::placement::{label_scale, layout_color};
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

/// Emit the hierarchical `category_path` Attach browser popup (s-771).
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn push_attach_browser_popup(
    view: &mut AdaptedViewBuilder<'_>,
    entries: &CategoryPathChildren,
    breadcrumb: Option<&Arc<str>>,
    hovered_binding: u32,
    border: u32,
    right_x: f32,
    right_w: f32,
    right_body_y: f32,
    footer_y: f32,
) {
    const ROW_H: f32 = 28.0;
    const BREADCRUMB_H: f32 = 22.0;

    let subcategories = attach_browser_subcategories_capped(entries);
    let components = &entries.components;
    let in_sublevel = breadcrumb.is_some();
    let breadcrumb_h = if in_sublevel { BREADCRUMB_H } else { 0.0 };
    let action_rows = usize::from(in_sublevel) + subcategories.len() + components.len();
    // Size to all rows (no silent truncation); short panels may overlap inspector body.
    let menu_h = 4.0 + breadcrumb_h + (action_rows as f32) * ROW_H + 4.0;
    let menu_w = 280.0_f32.min((right_w - 16.0).max(40.0));
    let menu_x = right_x + 8.0;
    let menu_y = (footer_y - menu_h - 4.0).max(right_body_y);

    view.push_rect_bound(
        INSPECT_ACTION_ATTACH_MENU_BG,
        LayoutRect::new(menu_x, menu_y, menu_w, menu_h),
        layout_color(CHROME_FILL),
        Some(card_payload()),
        Some(ACCENT.packed()),
    );

    let mut cur_y = menu_y + 4.0;
    if let Some(crumb) = breadcrumb {
        // Display-only breadcrumb row (binding = 0 -> clicks fall onto ATTACH_MENU_BG and keep popup open).
        view.push_label_bound(
            0,
            LayoutRect::new(menu_x + 10.0, cur_y + 3.0, (menu_w - 20.0).max(20.0), 16.0),
            LabelText::Shared(Arc::clone(crumb)),
            layout_color(MUTED),
            label_scale(13.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        cur_y += BREADCRUMB_H;
    }

    let mut push_row = |binding: u32, label: LabelText, is_folder: bool| {
        let iy = cur_y;
        cur_y += ROW_H;
        let fill = if hovered_binding == binding {
            CONTROL_HOT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            binding,
            LayoutRect::new(menu_x + 4.0, iy, (menu_w - 8.0).max(20.0), 24.0),
            layout_color(fill),
            Some(control_payload()),
            Some(border),
        );
        let text_w = if is_folder {
            (menu_w - 40.0).max(20.0)
        } else {
            (menu_w - 24.0).max(20.0)
        };
        view.push_label_bound(
            0,
            LayoutRect::new(menu_x + 12.0, iy + 4.0, text_w, 16.0),
            label,
            layout_color(TEXT),
            label_scale(15.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        if is_folder {
            view.push_label_bound(
                0,
                LayoutRect::new(menu_x + menu_w - 22.0, iy + 4.0, 12.0, 16.0),
                LabelText::Static(">"),
                layout_color(MUTED),
                label_scale(14.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
    };

    if in_sublevel {
        push_row(
            INSPECT_ACTION_ATTACH_BROWSER_BACK,
            LabelText::Shared(attach_browser_back_label()),
            false,
        );
    }
    // Mixed-level order: direct subcategories first, then direct ComponentSpec rows.
    for (sub_i, &seg) in subcategories.iter().enumerate() {
        push_row(
            attach_category_binding(sub_i as u16),
            LabelText::Static(seg),
            true,
        );
    }
    for &spec in components {
        push_row(
            attach_kind_binding(spec.kind.as_u16()),
            LabelText::Static(spec.title),
            false,
        );
    }
}
