//! Right pane (Inspector) layout: target bar, node/gizmo toolbars, scrollable body, and footer.
//!
//! Guarantees: scroll clamping before and after field emission, and footer emission before the
//! attach browser popup so popup hit-testing wins.
//! Non-guarantees: attach browser popup rendering (see `attach_popup`) or field rows (`inspector_fields`).

use alchemy_client_core::pending_edits::PendingEditOverlay;

use super::super::super::frame_view::{resolve_node_name, FrameViewPair};
use super::super::super::glass::{
    card_payload, control_payload, CARD_FILL, CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE, DANGER,
    FIELD_IDLE, MUTED, ROW_SELECT, TEXT,
};
use super::super::super::msdf::MSDF_ADVANCE_SCALE;
use super::super::bindings::{
    attach_component_footer_label, multi_del_label, multi_dup_label,
    INSPECT_ACTION_CLEAR_SELECTION, INSPECT_ACTION_DELETE_NODE, INSPECT_ACTION_GIZMO_ROTATE,
    INSPECT_ACTION_GIZMO_SCALE, INSPECT_ACTION_GIZMO_SNAP, INSPECT_ACTION_GIZMO_SPACE,
    INSPECT_ACTION_GIZMO_TRANSLATE, INSPECT_ACTION_MULTI_DELETE, INSPECT_ACTION_MULTI_DUPLICATE,
    INSPECT_ACTION_MULTI_SELECT_TOGGLE, INSPECT_ACTION_REPARENT_MODE, INSPECT_ACTION_SAVE_PREFAB,
    INSPECT_ACTION_TOGGLE_ATTACH_MENU,
};
use super::super::inspector_fields::push_inspector_fields;
use super::super::state::{inspector_max_scroll, HeldRefGrab, SpatialLensState};
use super::attach_popup::push_attach_browser_popup;
use super::placement::{label_scale, layout_color, push_entity_label, BAR_H, FOOTER_H, TOOL_H};
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

#[allow(clippy::too_many_arguments)]
pub(super) fn push_inspector_pane(
    view: &mut AdaptedViewBuilder<'_>,
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    right_x: f32,
    pane_top: f32,
    right_w: f32,
    pane_h: f32,
    border: u32,
    held_ref: Option<HeldRefGrab>,
) {
    let selected_entity = state
        .selected_entity_id
        .filter(|&eid| frame.scene.is_live(eid));
    state
        .formula_text
        .sync_from_scene(&frame.scene, selected_entity);
    state
        .shader_text
        .sync_from_scene(&frame.scene, selected_entity);
    // Right target bar (`None` / selected entity + `×` clear selection)
    view.push_rect_bound(
        0,
        LayoutRect::new(right_x, pane_top, right_w, BAR_H),
        layout_color(FIELD_IDLE),
        Some(control_payload()),
        Some(border),
    );
    match selected_entity {
        Some(eid) => {
            let name = resolve_node_name(&frame.scene, pending, state.draft.as_ref(), eid);
            push_entity_label(
                view,
                0,
                [right_x + 8.0, pane_top + 5.0, right_w - 36.0, 16.0],
                name,
                eid,
                layout_color(TEXT),
                label_scale(16.0),
            );
        }
        None => view.push_label_bound(
            0,
            LayoutRect::new(right_x + 8.0, pane_top + 5.0, right_w - 36.0, 16.0),
            LabelText::Static("None"),
            layout_color(MUTED),
            label_scale(16.0),
            Some(MSDF_ADVANCE_SCALE),
        ),
    }
    let right_clear_x = right_x + right_w - 24.0;
    let right_clear_fill = if state.hovered_binding == INSPECT_ACTION_CLEAR_SELECTION {
        CONTROL_HOT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_CLEAR_SELECTION,
        LayoutRect::new(right_clear_x, pane_top + 2.0, 22.0, BAR_H - 4.0),
        layout_color(right_clear_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_icon_bound(
        0,
        LayoutRect::new(right_clear_x + 4.0, pane_top + 6.0, 14.0, 14.0),
        "close",
        layout_color(TEXT),
    );

    // Right pane card container
    let right_card_y = pane_top + BAR_H + 4.0;
    let right_card_h = (pane_h - BAR_H - 4.0).max(40.0);
    view.push_rect_bound(
        0,
        LayoutRect::new(right_x, right_card_y, right_w, right_card_h),
        layout_color(CARD_FILL),
        Some(card_payload()),
        Some(border),
    );

    // Right toolbar row 1: Reparent / Save Prefab (or Multi Dup) / Delete (or Multi Del) (S13 / S14)
    let right_tool_y = right_card_y + 4.0;
    let selected_count = state
        .all_selected_entity_ids()
        .into_iter()
        .filter(|&id| frame.scene.is_live(id))
        .count();
    let multi_active = selected_count > 1;
    if selected_entity.is_some() {
        let gap = 4.0;
        let avail_w = (right_w - 12.0 - 2.0 * gap).max(60.0);
        let bw = avail_w / 3.0;
        let rep_active = state.reparent_pending_child == selected_entity;
        let dup_label = if multi_active {
            LabelText::Static(multi_dup_label(selected_count))
        } else {
            LabelText::Static("Save Prefab")
        };
        let del_label = if multi_active {
            LabelText::Static(multi_del_label(selected_count))
        } else {
            LabelText::Static("Delete")
        };
        let mid_binding = if multi_active {
            INSPECT_ACTION_MULTI_DUPLICATE
        } else {
            INSPECT_ACTION_SAVE_PREFAB
        };
        let del_binding = if multi_active {
            INSPECT_ACTION_MULTI_DELETE
        } else {
            INSPECT_ACTION_DELETE_NODE
        };
        let tool_btns = [
            (
                INSPECT_ACTION_REPARENT_MODE,
                if rep_active {
                    LabelText::Static("Pick Parent")
                } else {
                    LabelText::Static("Reparent")
                },
                if rep_active {
                    ROW_SELECT
                } else if state.hovered_binding == INSPECT_ACTION_REPARENT_MODE {
                    CONTROL_HOT
                } else {
                    CONTROL_IDLE
                },
            ),
            (
                mid_binding,
                dup_label,
                if state.hovered_binding == mid_binding {
                    CONTROL_HOT
                } else {
                    CONTROL_IDLE
                },
            ),
            (
                del_binding,
                del_label,
                if state.hovered_binding == del_binding {
                    CONTROL_DANGER
                } else {
                    CONTROL_IDLE
                },
            ),
        ];
        for (idx, (b_id, lbl, fill)) in tool_btns.into_iter().enumerate() {
            let bx = right_x + 6.0 + (idx as f32) * (bw + gap);
            view.push_rect_bound(
                b_id,
                LayoutRect::new(bx, right_tool_y, bw, TOOL_H - 4.0),
                layout_color(fill),
                Some(control_payload()),
                Some(if idx == 2 { DANGER.packed() } else { border }),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(bx + 6.0, right_tool_y + 4.0, (bw - 10.0).max(8.0), 14.0),
                lbl,
                layout_color(TEXT),
                label_scale(13.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }

        // Right toolbar row 2: 3D Gizmo (Move/Rot/Scale) + World/Local + Snap + Multi (S14)
        let gizmo_tool_y = right_tool_y + TOOL_H;
        let g_gap = 3.0;
        let g_avail_w = (right_w - 12.0 - 5.0 * g_gap).max(120.0);
        let g_bw = g_avail_w / 6.0;
        let snap_lbl = LabelText::Static(state.gizmo_snap.badge_label(state.gizmo_mode));
        let gizmo_btns = [
            (
                INSPECT_ACTION_GIZMO_TRANSLATE,
                LabelText::Static(alchemy_client_core::gizmo::GizmoMode::Translate.label()),
                state.gizmo_mode == alchemy_client_core::gizmo::GizmoMode::Translate,
            ),
            (
                INSPECT_ACTION_GIZMO_ROTATE,
                LabelText::Static(alchemy_client_core::gizmo::GizmoMode::Rotate.label()),
                state.gizmo_mode == alchemy_client_core::gizmo::GizmoMode::Rotate,
            ),
            (
                INSPECT_ACTION_GIZMO_SCALE,
                LabelText::Static(alchemy_client_core::gizmo::GizmoMode::Scale.label()),
                state.gizmo_mode == alchemy_client_core::gizmo::GizmoMode::Scale,
            ),
            (
                INSPECT_ACTION_GIZMO_SPACE,
                LabelText::Static(state.gizmo_space.label()),
                state.gizmo_space == alchemy_client_core::gizmo::GizmoSpace::Local,
            ),
            (
                INSPECT_ACTION_GIZMO_SNAP,
                snap_lbl,
                match state.gizmo_mode {
                    alchemy_client_core::gizmo::GizmoMode::Translate => {
                        state.gizmo_snap.grid_step_m > 0.0
                    }
                    alchemy_client_core::gizmo::GizmoMode::Rotate => {
                        state.gizmo_snap.angle_step_deg > 0.0
                    }
                    alchemy_client_core::gizmo::GizmoMode::Scale => {
                        state.gizmo_snap.scale_step > 0.0
                    }
                },
            ),
            (
                INSPECT_ACTION_MULTI_SELECT_TOGGLE,
                if state.multi_select_mode {
                    LabelText::Static("Multi*")
                } else {
                    LabelText::Static("Multi")
                },
                state.multi_select_mode,
            ),
        ];
        for (idx, (b_id, lbl, active)) in gizmo_btns.into_iter().enumerate() {
            let bx = right_x + 6.0 + (idx as f32) * (g_bw + g_gap);
            let fill = if active {
                ROW_SELECT
            } else if state.hovered_binding == b_id {
                CONTROL_HOT
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                b_id,
                LayoutRect::new(bx, gizmo_tool_y, g_bw, TOOL_H - 4.0),
                layout_color(fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(bx + 3.0, gizmo_tool_y + 4.0, (g_bw - 6.0).max(8.0), 14.0),
                lbl,
                layout_color(TEXT),
                label_scale(11.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
    }

    // Right body (above footer)
    let footer_y = right_card_y + right_card_h - FOOTER_H - 4.0;
    let right_body_y = right_card_y
        + if selected_entity.is_some() {
            TOOL_H * 2.0 + 4.0
        } else {
            4.0
        };
    let right_body_h = (footer_y - right_body_y - 4.0).max(0.0);

    // Clamp with last frame's content height before painting, so an overshoot never shows a
    // blank pane for a frame; the measured height below refreshes the bound for the next frame.
    state.inspector_scroll = state.inspector_scroll.clamp(
        0.0,
        inspector_max_scroll(state.inspector_content_h, right_body_h),
    );

    let mut inspector_content_h = 0.0_f32;
    if let Some(eid) = selected_entity {
        let pos_draft = state.scrub.as_ref().filter(|s| s.entity_id == eid);
        let clip = LayoutRect::new(right_x + 2.0, right_body_y, right_w - 4.0, right_body_h);
        view.with_clip(clip, |view| {
            inspector_content_h = push_inspector_fields(
                view,
                frame,
                pending,
                epoch,
                eid,
                right_x,
                right_body_y,
                right_body_y + right_body_h,
                right_w,
                state.inspector_scroll,
                state.hovered_binding,
                state.name_editing,
                pos_draft,
                state.draft.as_ref(),
                &state.collapsed_components,
                held_ref,
                &mut state.formula_text,
                &mut state.shader_text,
                state.read_only,
            );
        });
    }
    state.inspector_content_h = inspector_content_h;
    state.inspector_scroll = state
        .inspector_scroll
        .clamp(0.0, inspector_max_scroll(inspector_content_h, right_body_h));

    // Right footer: open attach browser (drawn before menu so open-menu hits win · s-716).
    let attach_fill = if selected_entity.is_none() {
        FIELD_IDLE
    } else if state.hovered_binding == INSPECT_ACTION_TOGGLE_ATTACH_MENU || state.attach_menu_open {
        CONTROL_HOT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_TOGGLE_ATTACH_MENU,
        LayoutRect::new(right_x + 6.0, footer_y, right_w - 12.0, FOOTER_H),
        layout_color(attach_fill),
        Some(control_payload()),
        Some(border),
    );
    // Shared (not Static): CJK footer needs Tier-2 atlas when available (s-716).
    view.push_label_bound(
        0,
        LayoutRect::new(right_x + 16.0, footer_y + 7.0, right_w - 32.0, 16.0),
        LabelText::Shared(attach_component_footer_label()),
        layout_color(if selected_entity.is_some() {
            TEXT
        } else {
            MUTED
        }),
        label_scale(15.0),
        Some(MSDF_ADVANCE_SCALE),
    );

    // Attach component browser (hierarchical `category_path` · s-716 / s-771). After footer so pick is last-wins.
    if state.attach_menu_open && selected_entity.is_some() {
        let hovered = state.hovered_binding;
        let in_sublevel = !state.attach_browser_path.is_empty();
        let (entries, breadcrumb) = state.ensure_attach_browser_cache();
        push_attach_browser_popup(
            view,
            entries,
            in_sublevel.then_some(breadcrumb),
            hovered,
            border,
            right_x,
            right_w,
            right_body_y,
            footer_y,
        );
    }
}
