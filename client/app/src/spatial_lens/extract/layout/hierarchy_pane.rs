//! Left pane (Hierarchy) layout: target bar, create/home toolbar, search field, and tree rows.
//!
//! Guarantees: viewport-windowed hierarchy emission clipped to the left card body.
//! Non-guarantees: right pane Inspector layout (see `inspector_pane`).

use std::sync::Arc;

use alchemy_client_core::pending_edits::PendingEditOverlay;

use super::super::super::frame_view::{resolve_node_name, FrameViewPair};
use super::super::super::glass::{
    card_payload, control_payload, ACCENT, CARD_FILL, CONTROL_HOT, CONTROL_IDLE, FIELD_FOCUS,
    FIELD_IDLE, MUTED, ROW_SELECT, TEXT,
};
use super::super::super::msdf::{measure_ascii_width, MSDF_ADVANCE_SCALE};
use super::super::bindings::{
    hierarchy_binding, hierarchy_collapse_binding, INSPECT_ACTION_CLEAR_HIERARCHY,
    INSPECT_ACTION_CREATE_BOX, INSPECT_ACTION_CREATE_EMPTY, INSPECT_ACTION_CREATE_LIGHT,
    INSPECT_ACTION_CREATE_SPHERE, INSPECT_ACTION_HIERARCHY_FILTER, INSPECT_ACTION_OPEN_ROOT,
    INSPECT_ACTION_REPARENT_ROOT,
};
use super::super::state::{GrabbedRefPayload, HeldRefGrab, SpatialLensState};
use super::placement::{
    label_scale, layout_color, push_entity_label, BAR_H, ROW_H, SEARCH_H, TOOL_H,
};
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

#[allow(clippy::too_many_arguments)]
pub(super) fn push_hierarchy_pane(
    view: &mut AdaptedViewBuilder<'_>,
    state: &SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    left_x: f32,
    pane_top: f32,
    left_w: f32,
    pane_h: f32,
    border: u32,
    row_start: usize,
    row_count: usize,
    held_ref: Option<HeldRefGrab>,
) {
    // Target bar (`None` / `Root` / custom `RootEntity` + `×` clear button)
    view.push_rect_bound(
        0,
        LayoutRect::new(left_x, pane_top, left_w, BAR_H),
        layout_color(FIELD_IDLE),
        Some(control_payload()),
        Some(border),
    );
    let target_label = if let Some(root_eid) = state
        .root_entity_id
        .filter(|&eid| eid != 0 && frame.scene.is_live(eid))
    {
        if let Some(name) = resolve_node_name(&frame.scene, pending, None, root_eid) {
            LabelText::Shared(Arc::from(name))
        } else {
            LabelText::Shared(Arc::from(format!("#{root_eid}")))
        }
    } else if state.hierarchy_root_open {
        LabelText::Static("Root")
    } else {
        LabelText::Static("None")
    };
    view.push_label_bound(
        0,
        LayoutRect::new(left_x + 8.0, pane_top + 5.0, left_w - 36.0, 16.0),
        target_label,
        layout_color(
            if state.hierarchy_root_open || state.root_entity_id.is_some() {
                TEXT
            } else {
                MUTED
            },
        ),
        label_scale(16.0),
        Some(MSDF_ADVANCE_SCALE),
    );
    let left_clear_x = left_x + left_w - 24.0;
    let left_clear_fill = if state.hovered_binding == INSPECT_ACTION_CLEAR_HIERARCHY {
        CONTROL_HOT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_CLEAR_HIERARCHY,
        LayoutRect::new(left_clear_x, pane_top + 2.0, 22.0, BAR_H - 4.0),
        layout_color(left_clear_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_icon_bound(
        0,
        LayoutRect::new(left_clear_x + 4.0, pane_top + 6.0, 14.0, 14.0),
        "close",
        layout_color(TEXT),
    );

    // Left pane card container (toolbar + hierarchy body)
    let left_card_y = pane_top + BAR_H + 4.0;
    let left_card_h = (pane_h - BAR_H - 4.0).max(40.0);
    view.push_rect_bound(
        0,
        LayoutRect::new(left_x, left_card_y, left_w, left_card_h),
        layout_color(CARD_FILL),
        Some(card_payload()),
        Some(border),
    );

    // Left toolbar: Create buttons (+E, +B, +S, +L · S13) + Home icon button (opens Root hierarchy)
    let home_w = 28.0;
    let home_x = left_x + left_w - home_w - 6.0;
    let home_y = left_card_y + 4.0;
    let create_buttons = [
        (INSPECT_ACTION_CREATE_EMPTY, "+E"),
        (INSPECT_ACTION_CREATE_BOX, "+B"),
        (INSPECT_ACTION_CREATE_SPHERE, "+S"),
        (INSPECT_ACTION_CREATE_LIGHT, "+L"),
    ];
    let mut cx = left_x + 6.0;
    let btn_w = 34.0;
    for (b_id, lbl) in create_buttons {
        if cx + btn_w + 4.0 > home_x {
            break;
        }
        let b_fill = if state.hovered_binding == b_id {
            CONTROL_HOT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            b_id,
            LayoutRect::new(cx, home_y, btn_w, TOOL_H - 4.0),
            layout_color(b_fill),
            Some(control_payload()),
            Some(border),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(cx + 6.0, home_y + 4.0, btn_w - 8.0, 14.0),
            LabelText::Static(lbl),
            layout_color(TEXT),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        cx += btn_w + 4.0;
    }
    let home_fill = if state.hovered_binding == INSPECT_ACTION_OPEN_ROOT {
        CONTROL_HOT
    } else if state.hierarchy_root_open {
        ROW_SELECT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_OPEN_ROOT,
        LayoutRect::new(home_x, home_y, home_w, TOOL_H - 4.0),
        layout_color(home_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_icon_bound(
        0,
        LayoutRect::new(home_x + 6.0, home_y + 4.0, 16.0, 16.0),
        "home",
        layout_color(TEXT),
    );

    // Hierarchy search field (S28 / P2-2)
    let search_y = left_card_y + TOOL_H + 2.0;
    let search_x = left_x + 6.0;
    let search_w = (left_w - 12.0).max(40.0);
    let filter_editing = state.is_editing_hierarchy_filter();
    let search_fill = if filter_editing {
        FIELD_FOCUS
    } else if state.hovered_binding == INSPECT_ACTION_HIERARCHY_FILTER {
        CONTROL_HOT
    } else {
        FIELD_IDLE
    };
    let search_border = if filter_editing {
        ACCENT.packed()
    } else {
        border
    };
    view.push_rect_bound(
        INSPECT_ACTION_HIERARCHY_FILTER,
        LayoutRect::new(search_x, search_y, search_w, SEARCH_H - 4.0),
        layout_color(search_fill),
        Some(control_payload()),
        Some(search_border),
    );
    let filter_text = state.hierarchy_filter();
    if filter_text.is_empty() && !filter_editing {
        view.push_label_bound(
            0,
            LayoutRect::new(search_x + 6.0, search_y + 3.0, search_w - 12.0, 16.0),
            LabelText::Static("Search..."),
            layout_color(MUTED),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    } else if !filter_text.is_empty() {
        view.push_label_bound(
            0,
            LayoutRect::new(search_x + 6.0, search_y + 3.0, search_w - 12.0, 16.0),
            LabelText::Shared(Arc::from(filter_text)),
            layout_color(TEXT),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    }
    if filter_editing {
        let typed_w = if filter_text.is_empty() {
            0.0
        } else {
            measure_ascii_width(filter_text, label_scale(14.0) * 12.0, MSDF_ADVANCE_SCALE)
        };
        let caret_x = (search_x + 6.0 + typed_w).min(search_x + search_w - 4.0);
        view.push_rect_bound(
            0,
            LayoutRect::new(caret_x, search_y + 4.0, 2.0, SEARCH_H - 12.0),
            layout_color(ACCENT),
            None,
            None,
        );
    }

    // Left body (clipped)
    let left_body_y = search_y + SEARCH_H + 2.0;
    let left_body_h = (left_card_h - TOOL_H - SEARCH_H - 8.0).max(0.0);
    if state.hierarchy_root_open && left_body_h > 0.0 {
        let clip = LayoutRect::new(left_x + 2.0, left_body_y, left_w - 4.0, left_body_h);
        view.with_clip(clip, |view| {
            let mut y = left_body_y + 2.0;
            // Root header line (drop target for click Reparent mode · S13 and Entity grab-drop · s-906)
            let pending_reparent = state.reparent_pending_child.is_some();
            let drop_reparent_root_valid =
                held_ref.is_some_and(|h| h.payload.can_reparent_to(&frame.scene, 0));
            let root_hovered = state.hovered_binding == INSPECT_ACTION_REPARENT_ROOT;
            let root_drop_highlight =
                pending_reparent || (drop_reparent_root_valid && root_hovered);
            if pending_reparent || drop_reparent_root_valid {
                let (root_fill, root_border) = if pending_reparent {
                    (
                        if root_hovered {
                            CONTROL_HOT
                        } else {
                            ROW_SELECT
                        },
                        ACCENT.packed(),
                    )
                } else if root_hovered {
                    (CONTROL_HOT, ACCENT.packed())
                } else {
                    (CONTROL_IDLE, border)
                };
                view.push_rect_bound(
                    INSPECT_ACTION_REPARENT_ROOT,
                    LayoutRect::new(left_x + 6.0, y, left_w - 12.0, ROW_H - 2.0),
                    layout_color(root_fill),
                    Some(control_payload()),
                    Some(root_border),
                );
            }
            view.push_label_bound(
                INSPECT_ACTION_REPARENT_ROOT,
                LayoutRect::new(left_x + 10.0, y + 4.0, left_w - 20.0, 16.0),
                LabelText::Static(if root_drop_highlight {
                    "* Root (Drop)"
                } else {
                    "* Root"
                }),
                layout_color(ACCENT),
                label_scale(16.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            y += ROW_H;

            let filter_active = !state.hierarchy_filter().trim().is_empty();
            let held_entity_reparent =
                held_ref.is_some_and(|h| matches!(h.payload, GrabbedRefPayload::Entity { .. }));
            for (offset, row) in state.hierarchy_cache[row_start..row_start + row_count]
                .iter()
                .enumerate()
            {
                if y + ROW_H > left_body_y + left_body_h {
                    break;
                }
                let vis_idx = (row_start + offset) as u32;
                let binding = hierarchy_binding(vis_idx);
                let indent = left_x + 12.0 + (row.depth as f32) * 12.0;
                let row_x = if row.has_children && !filter_active {
                    let toggle_w = 18.0;
                    let collapse_b = hierarchy_collapse_binding(vis_idx);
                    let collapse_fill = if state.hovered_binding == collapse_b {
                        CONTROL_HOT
                    } else {
                        CONTROL_IDLE
                    };
                    let is_collapsed = state.is_hierarchy_collapsed(row.entity_id);
                    view.push_rect_bound(
                        collapse_b,
                        LayoutRect::new(indent, y, toggle_w, ROW_H - 2.0),
                        layout_color(collapse_fill),
                        Some(control_payload()),
                        Some(border),
                    );
                    view.push_icon_bound(
                        0,
                        LayoutRect::new(indent + 2.0, y + 5.0, 14.0, 14.0),
                        if is_collapsed {
                            "chevron_right"
                        } else {
                            "chevron_down"
                        },
                        layout_color(ACCENT),
                    );
                    indent + toggle_w + 2.0
                } else {
                    indent
                };
                let is_hovered = state.hovered_binding == binding;
                let (fill, row_border) = if held_entity_reparent {
                    let valid_drop_target = is_hovered
                        && held_ref.is_some_and(|h| {
                            h.payload.can_reparent_to(&frame.scene, row.entity_id)
                        });
                    if valid_drop_target {
                        (CONTROL_HOT, ACCENT.packed())
                    } else if state.is_entity_selected(row.entity_id) {
                        (ROW_SELECT, border)
                    } else {
                        (CONTROL_IDLE, border)
                    }
                } else if state.is_entity_selected(row.entity_id) {
                    (ROW_SELECT, border)
                } else if is_hovered {
                    (CONTROL_HOT, border)
                } else {
                    (CONTROL_IDLE, border)
                };
                let row_w = (left_x + left_w - row_x - 6.0).max(20.0);
                view.push_rect_bound(
                    binding,
                    LayoutRect::new(row_x, y, row_w, ROW_H - 2.0),
                    layout_color(fill),
                    Some(control_payload()),
                    Some(row_border),
                );
                let name =
                    resolve_node_name(&frame.scene, pending, state.draft.as_ref(), row.entity_id);
                push_entity_label(
                    view,
                    binding,
                    [row_x + 8.0, y + 5.0, (row_w - 14.0).max(8.0), 16.0],
                    name,
                    row.entity_id,
                    layout_color(TEXT),
                    label_scale(15.0),
                );
                y += ROW_H;
            }
        });
    }
}
