//! Inspector body emission: Name, Active/Transform, Child/Parent create, and Component cards.
//!
//! Guarantees: returns scroll-independent total content height and emits only visible clipped rows.
//! Non-guarantees: individual component field rendering (see `component_field`) or GPU packing (see `pack`).

use std::collections::HashSet;

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_shared_sim::ComponentSpec;

use super::super::super::frame_view::{
    resolve_node_active, resolve_node_name, FrameViewPair, InspectorDraft,
};
use super::super::super::glass::{
    control_payload, ACCENT, CHROME_FILL, CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE, DANGER,
    FIELD_FOCUS, FIELD_IDLE, MUTED, ROW_SELECT, SHELL_BORDER, TEXT,
};
use super::super::super::msdf::{measure_ascii_width, MSDF_ADVANCE_SCALE};
use super::super::super::property_schema::{
    emit_schema_rows, PropertyRow, PropertyValue, SchemaLayoutMetrics, DEFAULT_LABEL_W,
};
use super::super::bindings::{
    comp_pick_ref_binding, comp_remove_binding, comp_toggle_binding, create_child_entity_label,
    create_parent_entity_label, INSPECT_ACTION_CREATE_CHILD_ENTITY,
    INSPECT_ACTION_CREATE_PARENT_ENTITY, INSPECT_FIELD_NAME, SLOT_ACTIVE_DESC, TRANSFORM_POS_DESC,
    TRANSFORM_ROT_DESC, TRANSFORM_SCALE_DESC,
};
use super::super::layout::{
    label_scale, layout_color, push_entity_label, row_id_for_entity, ROW_H,
};
use super::super::state::{
    component_kind_title, quat_to_euler_deg, InspectorScrub, RefBindPending,
};
use super::component_field::{push_component_field_row, ComponentFieldRowCtx};
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

#[allow(clippy::too_many_arguments)]
pub(in super::super) fn push_inspector_fields(
    view: &mut AdaptedViewBuilder<'_>,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    entity_id: u32,
    pane_x: f32,
    clip_top: f32,
    clip_bottom: f32,
    pane_w: f32,
    scroll_y: f32,
    hovered_binding: u32,
    name_editing: bool,
    pos_draft: Option<&InspectorScrub>,
    draft: Option<&InspectorDraft>,
    collapsed_components: &HashSet<u64>,
    ref_bind_pending: Option<RefBindPending>,
    formula_text: &crate::spatial_lens::formula_text::FormulaTextSurfaceState,
    read_only: bool,
) -> f32 {
    if !frame.scene.is_live(entity_id) {
        return 0.0;
    }
    let (mut px, mut py, mut pz) = row_id_for_entity(epoch, entity_id)
        .and_then(|row_id| {
            let curr = epoch.snapshots.load_curr();
            curr.world_transforms
                .get(row_id as usize)
                .map(|xf| (xf.position[0], xf.position[1], xf.position[2]))
        })
        .unwrap_or((0.0, 0.0, 0.0));
    if let Some(s) = pos_draft {
        // Dirty axes: absolute draft; clean axes keep Curr (physics drift · x00f4).
        if s.dirty[0] {
            px = s.draft_xyz[0];
        }
        if s.dirty[1] {
            py = s.draft_xyz[1];
        }
        if s.dirty[2] {
            pz = s.draft_xyz[2];
        }
    }

    let pad = 8.0;
    let border = SHELL_BORDER.packed();
    let label_x = pane_x + pad;
    let field_x = label_x + DEFAULT_LABEL_W + 6.0;
    let field_w = (pane_x + pane_w - pad - field_x).max(40.0);
    let mut y = clip_top + 4.0 - scroll_y;

    // 1. Name row (editable via desktop keyboard when focused)
    if y + ROW_H > clip_top && y < clip_bottom {
        view.push_label_bound(
            0,
            LayoutRect::new(label_x, y + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
            LabelText::Static("Name"),
            layout_color(TEXT),
            label_scale(ROW_H - 8.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let name_editing_node = name_editing
            && match draft {
                None => true,
                Some(InspectorDraft::Text {
                    entity_id: d_eid,
                    component_id: None,
                    ..
                }) => *d_eid == entity_id,
                _ => false,
            };
        let name_fill = if name_editing_node {
            FIELD_FOCUS
        } else if hovered_binding == INSPECT_FIELD_NAME {
            CONTROL_HOT
        } else {
            FIELD_IDLE
        };
        let name_border = if name_editing_node {
            ACCENT.packed()
        } else {
            border
        };
        view.push_rect_bound(
            INSPECT_FIELD_NAME,
            LayoutRect::new(field_x, y + 2.0, field_w, ROW_H - 4.0),
            layout_color(name_fill),
            Some(control_payload()),
            Some(name_border),
        );
        let name = resolve_node_name(&frame.scene, pending, draft, entity_id);
        // While typing into an empty Name, hide the "Entity <id>" placeholder so the caret sits
        // at the start of an empty field instead of overlapping the placeholder glyphs.
        let hide_placeholder = name_editing_node && name.is_none_or(|n| n.is_empty());
        if !hide_placeholder {
            push_entity_label(
                view,
                0,
                [
                    field_x + 6.0,
                    y + 5.0,
                    (field_w - 12.0).max(8.0),
                    ROW_H - 10.0,
                ],
                name,
                entity_id,
                layout_color(TEXT),
                label_scale(ROW_H - 8.0),
            );
        }
        if name_editing_node {
            // Caret: thin accent bar after the typed text (width measured, no string concat).
            let typed_w = name.filter(|n| !n.is_empty()).map_or(0.0, |n| {
                measure_ascii_width(n, label_scale(ROW_H - 8.0) * 12.0, MSDF_ADVANCE_SCALE)
            });
            let caret_x = (field_x + 6.0 + typed_w).min(field_x + field_w - 4.0);
            view.push_rect_bound(
                0,
                LayoutRect::new(caret_x, y + 5.0, 2.0, ROW_H - 10.0),
                layout_color(ACCENT),
                None,
                None,
            );
        }
    }
    y += ROW_H;

    // 2. Active + Position / Rotation / Scale (live world_transforms + active scalar draft · S13)
    let active = resolve_node_active(&frame.scene, pending, entity_id);
    let (mut rot, mut scale) = row_id_for_entity(epoch, entity_id)
        .and_then(|row_id| {
            let curr = epoch.snapshots.load_curr();
            curr.world_transforms.get(row_id as usize).map(|xf| {
                (
                    quat_to_euler_deg(xf.rotation),
                    [xf.scale[0] as f64, xf.scale[1] as f64, xf.scale[2] as f64],
                )
            })
        })
        .unwrap_or(([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]));
    if let Some(InspectorDraft::Scalar {
        entity_id: d_eid,
        component_id: None,
        field_id,
        sub_slot,
        current_value,
        ..
    }) = draft
    {
        if *d_eid == entity_id {
            if *field_id == alchemy_protocol::edit_field_id::ROT_QUAT {
                if let Some(slot) = rot.get_mut(*sub_slot as usize) {
                    *slot = *current_value as f64;
                }
            } else if let Some(axis) = alchemy_protocol::scale_field_axis(*field_id) {
                if let Some(slot) = scale.get_mut(axis) {
                    *slot = *current_value as f64;
                }
            }
        }
    }

    let slot_rows = [
        PropertyRow {
            desc: &SLOT_ACTIVE_DESC,
            value: PropertyValue::Bool(active),
        },
        PropertyRow {
            desc: &TRANSFORM_POS_DESC,
            value: PropertyValue::Vec3([px, py, pz]),
        },
        PropertyRow {
            desc: &TRANSFORM_ROT_DESC,
            value: PropertyValue::Vec3(rot),
        },
        PropertyRow {
            desc: &TRANSFORM_SCALE_DESC,
            value: PropertyValue::Vec3(scale),
        },
    ];
    let base_metrics = SchemaLayoutMetrics {
        origin_x: pane_x,
        start_y: y,
        clip_top,
        clip_bottom,
        width_px: pane_w,
        label_w: DEFAULT_LABEL_W,
        pad,
        row_h: ROW_H,
        text_color: layout_color(TEXT),
        row_fill: layout_color(FIELD_IDLE),
        hot_fill: layout_color(CONTROL_HOT),
        hovered_binding,
        label_scale: label_scale(ROW_H - 8.0),
        advance_scale: MSDF_ADVANCE_SCALE,
    };
    y = emit_schema_rows(view, &slot_rows, base_metrics) + 8.0;

    // 2b. Child / Parent entity create (s-717 · CJK Shared)
    let create_row_h = 26.0;
    for (binding, label) in [
        (
            INSPECT_ACTION_CREATE_CHILD_ENTITY,
            create_child_entity_label(),
        ),
        (
            INSPECT_ACTION_CREATE_PARENT_ENTITY,
            create_parent_entity_label(),
        ),
    ] {
        if y + create_row_h > clip_top && y < clip_bottom {
            let fill = if hovered_binding == binding {
                CONTROL_HOT
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                binding,
                LayoutRect::new(label_x, y, pane_w - 2.0 * pad, create_row_h - 2.0),
                layout_color(fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(label_x + 8.0, y + 4.0, pane_w - 2.0 * pad - 16.0, 16.0),
                LabelText::Shared(label),
                layout_color(TEXT),
                label_scale(14.0),
                Some(MSDF_ADVANCE_SCALE),
            );
        }
        y += create_row_h;
    }
    y += 4.0;

    // 3. Components header
    if y + 20.0 > clip_top && y < clip_bottom {
        view.push_label_bound(
            0,
            LayoutRect::new(label_x, y + 2.0, pane_w - 2.0 * pad, 16.0),
            LabelText::Static("Components:"),
            layout_color(MUTED),
            label_scale(15.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    }
    y += 22.0;

    // 4. Attached component cards from frozen SceneStore (S7 / s-770 role-filtered [Pick])
    for (ci, comp) in frame.scene.entity_components(entity_id).enumerate() {
        let collapsed = collapsed_components.contains(&comp.id);
        let toggle_b = comp_toggle_binding(ci);
        let remove_b = comp_remove_binding(ci);
        let pick_b = comp_pick_ref_binding(ci);
        let pick_this_comp = ref_bind_pending
            .is_some_and(|p| p.accepts_component_candidate(comp.kind, comp.attached, comp.enabled));
        // Component header bar
        if y + ROW_H > clip_top && y < clip_bottom {
            let hdr_fill = if hovered_binding == toggle_b {
                CONTROL_HOT
            } else {
                CHROME_FILL
            };
            let right_btns_w = if pick_this_comp { 72.0 } else { 26.0 };
            view.push_rect_bound(
                toggle_b,
                LayoutRect::new(
                    label_x,
                    y,
                    (pane_w - 2.0 * pad - right_btns_w).max(40.0),
                    ROW_H - 2.0,
                ),
                layout_color(hdr_fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_icon_bound(
                0,
                LayoutRect::new(label_x + 6.0, y + 5.0, 14.0, 14.0),
                if collapsed {
                    "chevron_right"
                } else {
                    "chevron_down"
                },
                layout_color(ACCENT),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(
                    label_x + 24.0,
                    y + 5.0,
                    (pane_w - 80.0 - if pick_this_comp { 46.0 } else { 0.0 }).max(24.0),
                    16.0,
                ),
                LabelText::Static(component_kind_title(comp.kind)),
                layout_color(ACCENT),
                label_scale(16.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            if pick_this_comp {
                let pick_x = pane_x + pane_w - pad - 68.0;
                let pick_fill = if hovered_binding == pick_b {
                    CONTROL_HOT
                } else {
                    ROW_SELECT
                };
                view.push_rect_bound(
                    pick_b,
                    LayoutRect::new(pick_x, y, 42.0, ROW_H - 2.0),
                    layout_color(pick_fill),
                    Some(control_payload()),
                    Some(ACCENT.packed()),
                );
                view.push_label_bound(
                    0,
                    LayoutRect::new(pick_x + 5.0, y + 5.0, 32.0, 14.0),
                    LabelText::Static("Pick"),
                    layout_color(TEXT),
                    label_scale(13.0),
                    Some(MSDF_ADVANCE_SCALE),
                );
            }
            let rm_x = pane_x + pane_w - pad - 22.0;
            let rm_fill = if hovered_binding == remove_b {
                CONTROL_DANGER
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                remove_b,
                LayoutRect::new(rm_x, y, 22.0, ROW_H - 2.0),
                layout_color(rm_fill),
                Some(control_payload()),
                Some(border),
            );
            view.push_icon_bound(
                0,
                LayoutRect::new(rm_x + 4.0, y + 5.0, 14.0, 14.0),
                "close",
                layout_color(DANGER),
            );
        }
        y += ROW_H;

        if !collapsed {
            let spec = ComponentSpec::lookup(comp.kind);
            let mut m = base_metrics;
            m.start_y = y;
            for (fi, field) in spec.fields.iter().enumerate() {
                let ctx = ComponentFieldRowCtx {
                    frame,
                    pending,
                    draft,
                    entity_id,
                    component_id: comp.id,
                    comp_index: ci,
                    field_index: fi,
                    field,
                    label_x,
                    field_x,
                    field_w,
                    clip_top,
                    clip_bottom,
                    border,
                    hovered_binding,
                    name_editing,
                    ref_bind_pending,
                };
                push_component_field_row(view, &mut m, &ctx);
            }
            y = m.start_y + 4.0;
        }
    }
    // 5. Formula DSL text surface card when a `FormulaRoot` entity is selected (s-912).
    y = crate::spatial_lens::formula_text::push_formula_text_section(
        view,
        formula_text,
        entity_id,
        read_only,
        label_x,
        pane_w - 2.0 * pad,
        y,
        clip_top,
        clip_bottom,
        hovered_binding,
        border,
    );
    // Content height independent of scroll (used for the scroll upper bound).
    y - (clip_top + 4.0 - scroll_y)
}
