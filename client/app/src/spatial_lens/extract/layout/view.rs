//! Top-level 2-pane `AdaptedLayout` view assembly (`build_lens_view`).
//!
//! Guarantees: clears output layout, renders shell + title bar (with SoftLease chrome), and
//! delegates left/right panes to `hierarchy_pane` and `inspector_pane`.
//! Non-guarantees: GPU primitive packing (see `inspector_fields::pack`).

use alchemy_client_core::pending_edits::PendingEditOverlay;

use super::super::super::frame_view::FrameViewPair;
use super::super::super::glass::{
    control_payload, shell_payload, shell_rect_inset, ACCENT, CHROME_FILL, CONTROL_DANGER,
    CONTROL_HOT, CONTROL_IDLE, DANGER, MUTED, ROW_SELECT, SHELL_BORDER, SHELL_FILL, TEXT,
};
use super::super::super::msdf::MSDF_ADVANCE_SCALE;
use super::super::bindings::INSPECT_ACTION_CLOSE_PANEL;
use super::super::state::{
    left_pane_width, GrabbedRefPayload, HeldRefGrab, SoftLeaseChrome, SpatialLensState, PANE_GAP,
};
use super::hierarchy_pane::push_hierarchy_pane;
use super::inspector_pane::push_inspector_pane;
use super::placement::{content_pad, label_scale, layout_color, TITLE_H};
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

/// Build Personal Lens paint+hit in canvas y-down (Resonite-style 2-pane layout · S7 pure Lens).
///
/// Reads Hierarchy and Inspector state exclusively from the frozen [`FrameViewPair`]
/// (`Arc<SceneStore>`) + [`PendingEditOverlay`] + `state.draft`.
/// Returns how many hierarchy rows were emitted.
#[cfg(test)]
pub fn build_lens_view(
    out: &mut AdaptedLayout,
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
) -> usize {
    build_lens_view_with_held_ref(out, state, frame, pending, epoch, None)
}

/// Build Personal Lens paint+hit with optional controller-scoped [`HeldRefGrab`] visual feedback (s-905).
pub fn build_lens_view_with_held_ref(
    out: &mut AdaptedLayout,
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    held_ref: Option<HeldRefGrab>,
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
    if state.read_only {
        view.push_label_bound(
            0,
            LayoutRect::new(pad + 190.0, title_y + 6.0, 120.0, 18.0),
            LabelText::Static("VIEW ONLY"),
            layout_color(MUTED),
            label_scale(16.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    } else if let Some(held) = held_ref {
        // Local volatile held-reference chip (0-byte sync · s-905).
        let chip_x = pad + 190.0;
        let chip_w = 170.0_f32.min((w - pad - 250.0 - chip_x).max(80.0));
        view.push_rect_bound(
            0,
            LayoutRect::new(chip_x, title_y + 3.0, chip_w, TITLE_H - 6.0),
            layout_color(ROW_SELECT),
            Some(control_payload()),
            Some(ACCENT.packed()),
        );
        match held.payload {
            GrabbedRefPayload::Entity { entity_id } => {
                view.push_label_bound(
                    0,
                    LayoutRect::new(chip_x + 6.0, title_y + 6.0, 46.0, 16.0),
                    LabelText::Static("Ref #"),
                    layout_color(ACCENT),
                    label_scale(14.0),
                    Some(MSDF_ADVANCE_SCALE),
                );
                view.push_direct_number(
                    0,
                    LayoutRect::new(
                        chip_x + 52.0,
                        title_y + 6.0,
                        (chip_w - 58.0).max(20.0),
                        16.0,
                    ),
                    layout_color(TEXT),
                    f64::from(entity_id),
                    0,
                );
            }
            GrabbedRefPayload::Component { component_id, .. } => {
                view.push_label_bound(
                    0,
                    LayoutRect::new(chip_x + 6.0, title_y + 6.0, 56.0, 16.0),
                    LabelText::Static("Ref C#"),
                    layout_color(ACCENT),
                    label_scale(14.0),
                    Some(MSDF_ADVANCE_SCALE),
                );
                view.push_direct_number(
                    0,
                    LayoutRect::new(
                        chip_x + 62.0,
                        title_y + 6.0,
                        (chip_w - 68.0).max(20.0),
                        16.0,
                    ),
                    layout_color(TEXT),
                    component_id as f64,
                    0,
                );
            }
        }
    }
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
    // Close panel `×` button on top-right (non-interactive in view-only mode · s-887).
    let close_x = w - pad - 26.0;
    let close_binding = if state.read_only {
        0
    } else {
        INSPECT_ACTION_CLOSE_PANEL
    };
    let close_fill = if !state.read_only && state.hovered_binding == INSPECT_ACTION_CLOSE_PANEL {
        CONTROL_HOT
    } else {
        CONTROL_IDLE
    };
    view.push_rect_bound(
        close_binding,
        LayoutRect::new(close_x, title_y + 3.0, 22.0, 24.0),
        layout_color(close_fill),
        Some(control_payload()),
        Some(border),
    );
    view.push_icon_bound(
        0,
        LayoutRect::new(close_x + 4.0, title_y + 8.0, 14.0, 14.0),
        "close",
        layout_color(if state.read_only { MUTED } else { TEXT }),
    );

    // --- 2-pane geometry ---
    let pane_top = title_y + TITLE_H + 6.0;
    let pane_h = (h - pane_top - pad).max(60.0);
    let left_x = pad;
    let left_w = left_pane_width(w);
    let right_x = left_x + left_w + PANE_GAP;
    let right_w = (w - pad - right_x).max(160.0);

    let effective_held_ref = if state.read_only { None } else { held_ref };
    push_hierarchy_pane(
        &mut view,
        state,
        frame,
        pending,
        left_x,
        pane_top,
        left_w,
        pane_h,
        border,
        row_start,
        row_count,
        effective_held_ref,
    );
    push_inspector_pane(
        &mut view,
        state,
        frame,
        pending,
        epoch,
        right_x,
        pane_top,
        right_w,
        pane_h,
        border,
        effective_held_ref,
    );

    row_count
}
