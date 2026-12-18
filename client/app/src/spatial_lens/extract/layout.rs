//! Spatial Lens panel placement and 2-pane `AdaptedLayout` view builder (`build_lens_view`).
//!
//! Guarantees: viewport-window Hierarchy + Inspector pane layout, panel placement in front of
//! eye/ray, and selected-entity scrub when an entity is no longer live.
//! Non-guarantees: per-component Inspector field rows (see `inspector_fields`) or GPU upload.

use std::sync::Arc;

use alchemy_shared_sim::CategoryPathChildren;
use glam::{Mat4, Vec3};

use super::super::binding::{attach_category_binding, attach_kind_binding};
use super::super::frame_view::{resolve_node_name, FrameViewPair};
use super::super::glass::{
    card_payload, control_payload, shell_payload, shell_rect_inset, ACCENT, CARD_FILL, CHROME_FILL,
    CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE, DANGER, FIELD_FOCUS, FIELD_IDLE, MUTED, ROW_SELECT,
    SHELL_BORDER, SHELL_FILL, TEXT,
};
use super::super::msdf::{measure_ascii_width, MSDF_ADVANCE_SCALE};
use crate::scene::{CameraLook, EntityPose};
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder, LabelText};
use crate::system_ui::{Color as LayoutColor, Rect as LayoutRect};
use alchemy_client_core::pending_edits::PendingEditOverlay;

use super::bindings::*;
use super::inspector_fields::push_inspector_fields;
use super::state::{
    inspector_max_scroll, left_pane_width, SoftLeaseChrome, SpatialLensState, PANE_GAP,
};

pub(super) const ROW_H: f32 = 26.0;
pub(super) const SEARCH_H: f32 = 26.0;
pub(super) const TITLE_H: f32 = 30.0;
pub(super) const BAR_H: f32 = 26.0;
pub(super) const TOOL_H: f32 = 28.0;
pub(super) const FOOTER_H: f32 = 30.0;
/// Preferred content margin from board edge (px).
pub(super) const PAD_MIN: f32 = 8.0;

/// Content pad ≥ shell inset so chrome/rows cannot sit outside shell fill if glow SCALE grows.
#[inline]
pub(super) fn content_pad() -> f32 {
    PAD_MIN.max(super::super::glass::shell_board_inset_pad())
}

/// Resolve live dense row index for `entity_id` from Curr snapshot (S7).
pub fn row_id_for_entity(epoch: &EpochViewState, entity_id: u32) -> Option<u32> {
    let curr = epoch.snapshots.load_curr();
    curr.owner_scope
        .iter()
        .enumerate()
        .find(|&(idx, &eid)| {
            eid == entity_id
                && curr.readiness.get(idx).is_some_and(|m| {
                    !m.contains(alchemy_shared_sim::tape::ReadinessMask::TOMBSTONE)
                })
        })
        .map(|(idx, _)| idx as u32)
}

/// Clear Lens selection when the selected entity is no longer live in `frame.scene` (S7).
///
/// Returns `entity_id` of a dropped Inspector scrub so the caller can clear
/// [`crate::sync::pending_local_ops::PendingLocalGate`].
pub fn scrub_selected_entity(state: &mut SpatialLensState, frame: &FrameViewPair) -> Option<u32> {
    if let Some(eid) = state.selected_entity_id {
        if !frame.scene.is_live(eid) {
            state.selected_entity_id = None;
            state.reset_transient_ui();
        }
    }
    let drop_scrub = state.scrub.as_ref().is_some_and(|s| {
        state.selected_entity_id != Some(s.entity_id) || !frame.scene.is_live(s.entity_id)
    });
    if drop_scrub {
        state.scrub.take().map(|s| s.entity_id)
    } else {
        None
    }
}

/// Place the Spatial Lens board `distance_m` in front of an arbitrary `(origin, forward)` ray,
/// **horizon-locked** (no roll) via [`crate::world_hit::horizon_locked_orient`] (S10).
///
/// Device-agnostic entry point shared by Desktop (`desktop_look_ray`) and OpenXR (`head_pos`, `head_forward`).
pub fn place_in_front_of_ray(
    state: &mut SpatialLensState,
    origin: Vec3,
    forward: Vec3,
    distance_m: f32,
) {
    let mut fwd = forward.normalize_or_zero();
    if fwd.length_squared() < 1e-8 {
        fwd = Vec3::NEG_Z;
    }
    let yaw = fwd.x.atan2(-fwd.z);
    let pos = origin + fwd * distance_m.max(0.4);
    // Local −Z = look forward; local +Z faces the user (matches Dash `head_orient`).
    let rot = crate::world_hit::horizon_locked_orient(fwd, yaw);
    state.world_matrix = Mat4::from_rotation_translation(rot, pos);
    // Snap places the board at working distance — reset hysteresis (x0104).
    state.lod_level = 0;
}

/// Place the Spatial Lens board `distance_m` in front of `(eye, look)`,
/// **horizon-locked** (no roll) via [`crate::world_hit::horizon_locked_orient`] —
/// same contract as Desktop Dash plates.
#[allow(dead_code)] // P2-2: テスト専用 — prod uses place_in_front_of_ray
pub fn place_in_front_of_eye(
    state: &mut SpatialLensState,
    eye: EntityPose,
    look: CameraLook,
    distance_m: f32,
) {
    let yaw = look.yaw;
    let pitch = look.pitch.clamp(-1.54, 1.54);
    let mut forward = Vec3::new(
        yaw.sin() * pitch.cos(),
        pitch.sin(),
        -yaw.cos() * pitch.cos(),
    )
    .normalize_or_zero();
    if forward.length_squared() < 1e-8 {
        forward = Vec3::NEG_Z;
    }
    let eye_pos = Vec3::new(eye.x, eye.y, eye.z);
    let pos = eye_pos + forward * distance_m.max(0.4);
    // Local −Z = look forward; local +Z faces the user (matches Dash `head_orient`).
    let rot = crate::world_hit::horizon_locked_orient(forward, yaw);
    state.world_matrix = Mat4::from_rotation_translation(rot, pos);
    // Snap places the board at working distance — reset hysteresis (x0104).
    state.lod_level = 0;
}

#[inline]
pub(super) fn layout_color(c: super::super::glass::GlassColor) -> LayoutColor {
    LayoutColor::rgba(c.rgba[0], c.rgba[1], c.rgba[2], c.rgba[3])
}

#[inline]
pub(super) fn label_scale(size_px: f32) -> f32 {
    (size_px / 12.0).max(1.0)
}

/// Entity title: custom Name (shared `Arc` → no per-frame string alloc) or `Entity` + id.
///
/// `id_binding` is the hit binding for the fallback id number (e.g. the hierarchy row binding);
/// the name label itself is always decorative (`binding_id = 0`).
#[allow(clippy::too_many_arguments)]
pub(super) fn push_entity_label(
    view: &mut AdaptedViewBuilder<'_>,
    id_binding: u32,
    rect: [f32; 4],
    name: Option<&str>,
    entity_id: u32,
    color: LayoutColor,
    scale: f32,
) {
    let [x, y, w, h] = rect;
    match name.filter(|n| !n.is_empty()) {
        Some(n) => view.push_label_bound(
            0,
            LayoutRect::new(x, y, w, h),
            LabelText::Shared(Arc::from(n)),
            color,
            scale,
            Some(MSDF_ADVANCE_SCALE),
        ),
        None => {
            view.push_label_bound(
                0,
                LayoutRect::new(x, y, 44.0, h),
                LabelText::Static("Entity"),
                color,
                scale,
                Some(MSDF_ADVANCE_SCALE),
            );
            view.push_direct_number(
                id_binding,
                LayoutRect::new(x + 48.0, y, (w - 48.0).max(8.0), h),
                color,
                f64::from(entity_id),
                0,
            );
        }
    }
}

/// Build Personal Lens paint+hit in canvas y-down (Resonite-style 2-pane layout · S7 pure Lens).
///
/// Reads Hierarchy and Inspector state exclusively from the frozen [`FrameViewPair`]
/// (`Arc<SceneStore>`) + [`PendingEditOverlay`] + `state.draft`.
/// Returns how many hierarchy rows were emitted.
pub fn build_lens_view(
    out: &mut AdaptedLayout,
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
) -> usize {
    out.clear();
    if !state.visible {
        return 0;
    }

    let (row_start, row_count) = if state.hierarchy_root_open {
        let total = state.ensure_hierarchy_cache(frame).len();
        if total == 0 {
            state.hierarchy_scroll = 0;
            (0, 0)
        } else {
            let max_scroll = total.saturating_sub(1);
            if state.hierarchy_scroll > max_scroll {
                state.hierarchy_scroll = max_scroll;
            }
            let start = state.hierarchy_scroll;
            let count = (total - start).min(state.hierarchy_window);
            (start, count)
        }
    } else {
        (0, 0)
    };

    let border = SHELL_BORDER.packed();
    let pad = content_pad();
    let w = state.width_px;
    let h = state.height_px;
    let shell_active = state.hovered_binding != 0;

    let mut view = AdaptedViewBuilder::new(out);
    let shell = shell_rect_inset(w, h);
    view.push_rect_bound(
        0,
        LayoutRect::new(shell[0], shell[1], shell[2], shell[3]),
        layout_color(SHELL_FILL),
        Some(shell_payload(shell_active)),
        Some(border),
    );

    // --- Top title bar ---
    let title_y = pad;
    let (chrome_fill, chrome_border, lease_label) = match state.soft_lease {
        Some(SoftLeaseChrome { is_mine: true, .. }) => (CHROME_FILL, ACCENT.packed(), ACCENT),
        Some(SoftLeaseChrome { is_mine: false, .. }) => (CONTROL_DANGER, DANGER.packed(), DANGER),
        None => (CHROME_FILL, border, MUTED),
    };
    view.push_rect_bound(
        0,
        LayoutRect::new(pad, title_y, w - 2.0 * pad, TITLE_H),
        layout_color(chrome_fill),
        Some(control_payload()),
        Some(chrome_border),
    );
    view.push_label_bound(
        0,
        LayoutRect::new(pad + 10.0, title_y + 6.0, 200.0, 18.0),
        LabelText::Static("Scene Inspector"),
        layout_color(TEXT),
        label_scale(18.0),
        Some(MSDF_ADVANCE_SCALE),
    );
    if let Some(lease) = state.soft_lease {
        let lk_x = w - pad - 240.0;
        view.push_label_bound(
            0,
            LayoutRect::new(lk_x, title_y + 6.0, 28.0, 18.0),
            LabelText::Static("LK"),
            layout_color(lease_label),
            label_scale(18.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let holder_lo = (lease.holder_actor_id & 0xffff_ffff) as f64;
        view.push_direct_number(
            0,
            LayoutRect::new(lk_x + 30.0, title_y + 3.0, 160.0, 24.0),
            layout_color(lease_label),
            holder_lo,
            0,
        );
    }
    // Close panel `×` button on top-right.
    let close_x = w - pad - 26.0;
    let close_fill = if state.hovered_binding == INSPECT_ACTION_CLOSE_PANEL {
        CONTROL_HOT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        INSPECT_ACTION_CLOSE_PANEL,
        LayoutRect::new(close_x, title_y + 3.0, 22.0, 24.0),
        layout_color(close_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_icon_bound(
        0,
        LayoutRect::new(close_x + 4.0, title_y + 8.0, 14.0, 14.0),
        "close",
        layout_color(TEXT),
    );

    // --- 2-pane geometry ---
    let pane_top = title_y + TITLE_H + 6.0;
    let pane_h = (h - pane_top - pad).max(60.0);
    let left_x = pad;
    let left_w = left_pane_width(w);
    let right_x = left_x + left_w + PANE_GAP;
    let right_w = (w - pad - right_x).max(160.0);

    // ================= LEFT PANE (Hierarchy) =================
    // Target bar (`None` / `Root` + `×` clear button)
    view.push_rect_bound(
        0,
        LayoutRect::new(left_x, pane_top, left_w, BAR_H),
        layout_color(FIELD_IDLE),
        Some(control_payload()),
        Some(border),
    );
    view.push_label_bound(
        0,
        LayoutRect::new(left_x + 8.0, pane_top + 5.0, left_w - 36.0, 16.0),
        LabelText::Static(if state.hierarchy_root_open {
            "Root"
        } else {
            "None"
        }),
        layout_color(if state.hierarchy_root_open {
            TEXT
        } else {
            MUTED
        }),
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
            // Root header line (clickable drop target when reparent_pending_child is active · S13)
            if state.reparent_pending_child.is_some() {
                let root_fill = if state.hovered_binding == INSPECT_ACTION_REPARENT_ROOT {
                    CONTROL_HOT
                } else {
                    ROW_SELECT
                };
                view.push_rect_bound(
                    INSPECT_ACTION_REPARENT_ROOT,
                    LayoutRect::new(left_x + 6.0, y, left_w - 12.0, ROW_H - 2.0),
                    layout_color(root_fill),
                    Some(control_payload()),
                    Some(ACCENT.packed()),
                );
            }
            view.push_label_bound(
                INSPECT_ACTION_REPARENT_ROOT,
                LayoutRect::new(left_x + 10.0, y + 4.0, left_w - 20.0, 16.0),
                LabelText::Static(if state.reparent_pending_child.is_some() {
                    "* Root (Drop)"
                } else {
                    "* Root"
                }),
                layout_color(ACCENT),
                label_scale(16.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            y += ROW_H;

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
                let fill = if state.is_entity_selected(row.entity_id) {
                    ROW_SELECT
                } else if state.hovered_binding == binding {
                    CONTROL_HOT
                } else {
                    CONTROL_IDLE
                };
                let row_w = (left_x + left_w - indent - 6.0).max(20.0);
                view.push_rect_bound(
                    binding,
                    LayoutRect::new(indent, y, row_w, ROW_H - 2.0),
                    layout_color(fill),
                    Some(control_payload()),
                    Some(border),
                );
                let name =
                    resolve_node_name(&frame.scene, pending, state.draft.as_ref(), row.entity_id);
                push_entity_label(
                    view,
                    binding,
                    [indent + 8.0, y + 5.0, (row_w - 14.0).max(8.0), 16.0],
                    name,
                    row.entity_id,
                    layout_color(TEXT),
                    label_scale(15.0),
                );
                y += ROW_H;
            }
        });
    }

    // ================= RIGHT PANE (Inspector) =================
    let selected_entity = state
        .selected_entity_id
        .filter(|&eid| frame.scene.is_live(eid));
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
                &mut view,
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
                state.ref_bind_pending,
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
            &mut view,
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

    row_count
}

/// Emit the hierarchical `category_path` Attach browser popup (s-771).
///
/// Guarantees:
/// - When `breadcrumb` is `Some` (non-root level), emits a display-only breadcrumb row
///   (`binding = 0`, non-clickable) followed by the single-step back button
///   (`INSPECT_ACTION_ATTACH_BROWSER_BACK`).
/// - Ordering for mixed levels is strictly direct subcategories first (capped to 16 via 4-bit
///   `sub_slot`) followed by direct [`alchemy_shared_sim::ComponentSpec`] rows.
/// - Zero per-frame heap allocations (`Arc::clone` + `LabelText::Static`).
#[allow(clippy::too_many_arguments)]
pub(super) fn push_attach_browser_popup(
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
