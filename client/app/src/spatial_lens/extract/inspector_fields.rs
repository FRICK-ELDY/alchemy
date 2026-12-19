//! Inspector property/component field emission and GPU primitive packing entrypoints.
//!
//! Guarantees: emits Transform / Component / Child・Parent entity rows into `AdaptedViewBuilder` and
//! packs `GpuUiPrim` buffers for Personal Lens (Tier-1 / Tier-2) and demo panels.
//! Non-guarantees: Hierarchy tree layout (see `layout`) or state mutation (see `state`).

use std::collections::HashSet;

use alchemy_shared_sim::{ComponentSpec, FieldSpec, FieldValueKind, PropValue};
use glam::{Mat4, Vec3};

use super::super::binding::{comp_field_binding, COMP_FIELD_SUB_CLEAR, COMP_FIELD_SUB_PRIMARY};
use super::super::frame_view::{
    resolve_component_field, resolve_node_active, resolve_node_name, FrameViewPair, InspectorDraft,
};
use super::super::glass::{
    control_payload, shell_payload, shell_rect_inset, ACCENT, CHROME_FILL, CONTROL_DANGER,
    CONTROL_HOT, CONTROL_IDLE, DANGER, FIELD_FOCUS, FIELD_IDLE, MUTED, ROW_SELECT, SHELL_BORDER,
    SHELL_FILL, TEXT,
};
use super::super::msdf::{
    measure_ascii_width, push_ascii_glyphs, AsciiGlyphBlit, MSDF_ADVANCE_SCALE,
};
use super::super::prim::{
    pack_direct_number, pack_panel_kind, pack_rgba8, GpuPanelHeader, GpuUiPrim, UiPrimKind,
};
use super::super::property_schema::{
    emit_schema_rows, PropertyDescriptor, PropertyKind, PropertyRow, PropertyValue,
    SchemaLayoutMetrics, DEFAULT_LABEL_W,
};
use crate::sync::epoch_view::EpochViewState;
use crate::system_ui::paint::{pack_paint_to_gpu, AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;
use alchemy_client_core::pending_edits::PendingEditOverlay;

use super::bindings::*;
use super::layout::{
    build_lens_view, label_scale, layout_color, push_entity_label, row_id_for_entity, ROW_H,
};
use super::state::{
    component_kind_title, quat_to_euler_deg, InspectorScrub, RefBindPending, SpatialLensState,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn push_inspector_fields(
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
                let binding = comp_field_binding(ci as u16, fi as u16, COMP_FIELD_SUB_PRIMARY);
                let resolved = resolve_component_field(
                    &frame.scene,
                    pending,
                    draft,
                    entity_id,
                    comp.id,
                    field,
                );
                match field.kind {
                    FieldValueKind::EntityRef | FieldValueKind::ComponentRef { .. } => {
                        let ry = m.start_y;
                        let is_comp_ref = matches!(field.kind, FieldValueKind::ComponentRef { .. });
                        let is_pending_this = ref_bind_pending.is_some_and(|p| {
                            p.owner_entity_id == entity_id
                                && p.component_id == comp.id
                                && p.field_id == field.field_id
                        });
                        if ry + ROW_H > clip_top && ry < clip_bottom {
                            let clear_b =
                                comp_field_binding(ci as u16, fi as u16, COMP_FIELD_SUB_CLEAR);
                            view.push_label_bound(
                                0,
                                LayoutRect::new(label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
                                LabelText::Static(field.label),
                                layout_color(TEXT),
                                label_scale(14.0),
                                Some(MSDF_ADVANCE_SCALE),
                            );
                            let clr_w = 34.0;
                            let gap = 4.0;
                            let bind_w = (field_w - clr_w - gap).max(40.0);
                            let bind_fill = if is_pending_this {
                                ROW_SELECT
                            } else if hovered_binding == binding {
                                CONTROL_HOT
                            } else {
                                FIELD_IDLE
                            };
                            let bind_border = if is_pending_this {
                                ACCENT.packed()
                            } else {
                                border
                            };
                            view.push_rect_bound(
                                binding,
                                LayoutRect::new(field_x, ry + 1.0, bind_w, ROW_H - 4.0),
                                layout_color(bind_fill),
                                Some(control_payload()),
                                Some(bind_border),
                            );
                            let val_color =
                                layout_color(if is_pending_this { ACCENT } else { TEXT });
                            let val_rect = LayoutRect::new(
                                field_x + 6.0,
                                ry + 5.0,
                                (bind_w - 10.0).max(8.0),
                                14.0,
                            );
                            if is_pending_this {
                                view.push_label_bound(
                                    0,
                                    val_rect,
                                    LabelText::Static("Pick..."),
                                    val_color,
                                    label_scale(13.0),
                                    Some(MSDF_ADVANCE_SCALE),
                                );
                            } else if is_comp_ref {
                                match resolved {
                                    PropValue::ComponentRef(cid) if cid != 0 => {
                                        view.push_label_bound(
                                            0,
                                            LayoutRect::new(field_x + 6.0, ry + 5.0, 20.0, 14.0),
                                            LabelText::Static("C#"),
                                            val_color,
                                            label_scale(13.0),
                                            Some(MSDF_ADVANCE_SCALE),
                                        );
                                        // Note: component IDs are monotonic sequential (< 2^53) in S5..S15;
                                        // switch to native u64 direct-number formatting if hash-derived IDs are introduced.
                                        view.push_direct_number(
                                            0,
                                            LayoutRect::new(
                                                field_x + 26.0,
                                                ry + 5.0,
                                                (bind_w - 30.0).max(8.0),
                                                14.0,
                                            ),
                                            val_color,
                                            cid as f64,
                                            0,
                                        );
                                    }
                                    _ => {
                                        view.push_label_bound(
                                            0,
                                            val_rect,
                                            LabelText::Static("None (Bind)"),
                                            val_color,
                                            label_scale(13.0),
                                            Some(MSDF_ADVANCE_SCALE),
                                        );
                                    }
                                }
                            } else {
                                match resolved {
                                    PropValue::EntityRef(id) if id != 0 => {
                                        view.push_label_bound(
                                            0,
                                            LayoutRect::new(field_x + 6.0, ry + 5.0, 12.0, 14.0),
                                            LabelText::Static("#"),
                                            val_color,
                                            label_scale(13.0),
                                            Some(MSDF_ADVANCE_SCALE),
                                        );
                                        view.push_direct_number(
                                            0,
                                            LayoutRect::new(
                                                field_x + 18.0,
                                                ry + 5.0,
                                                (bind_w - 22.0).max(8.0),
                                                14.0,
                                            ),
                                            val_color,
                                            f64::from(id),
                                            0,
                                        );
                                    }
                                    _ => {
                                        view.push_label_bound(
                                            0,
                                            val_rect,
                                            LabelText::Static("None (Bind)"),
                                            val_color,
                                            label_scale(13.0),
                                            Some(MSDF_ADVANCE_SCALE),
                                        );
                                    }
                                }
                            }
                            let clr_x = field_x + bind_w + gap;
                            let clr_fill = if hovered_binding == clear_b {
                                CONTROL_DANGER
                            } else {
                                CONTROL_IDLE
                            };
                            view.push_rect_bound(
                                clear_b,
                                LayoutRect::new(clr_x, ry + 1.0, clr_w, ROW_H - 4.0),
                                layout_color(clr_fill),
                                Some(control_payload()),
                                Some(border),
                            );
                            view.push_label_bound(
                                0,
                                LayoutRect::new(clr_x + 5.0, ry + 5.0, clr_w - 8.0, 14.0),
                                LabelText::Static("Clr"),
                                layout_color(MUTED),
                                label_scale(13.0),
                                Some(MSDF_ADVANCE_SCALE),
                            );
                        }
                        m.start_y = ry + ROW_H;
                    }
                    FieldValueKind::Utf8Text | FieldValueKind::AssetUri => {
                        let ry = m.start_y;
                        let is_asset_uri = matches!(field.kind, FieldValueKind::AssetUri);
                        if ry + ROW_H > clip_top && ry < clip_bottom {
                            let editing_this = name_editing
                                && matches!(
                                    draft,
                                    Some(InspectorDraft::Text {
                                        entity_id: d_eid,
                                        component_id: Some(d_cid),
                                        field_id: d_fid,
                                        ..
                                    }) if *d_eid == entity_id
                                        && *d_cid == comp.id
                                        && *d_fid == field.field_id
                                );
                            let text_slice = match &resolved {
                                PropValue::Bytes(b) => std::str::from_utf8(b).unwrap_or(""),
                                _ => "",
                            };
                            view.push_label_bound(
                                0,
                                LayoutRect::new(label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
                                LabelText::Static(field.label),
                                layout_color(TEXT),
                                label_scale(14.0),
                                Some(MSDF_ADVANCE_SCALE),
                            );
                            let field_fill = if editing_this {
                                FIELD_FOCUS
                            } else if hovered_binding == binding {
                                CONTROL_HOT
                            } else {
                                FIELD_IDLE
                            };
                            let field_border = if editing_this {
                                ACCENT.packed()
                            } else {
                                border
                            };
                            view.push_rect_bound(
                                binding,
                                LayoutRect::new(field_x, ry + 1.0, field_w, ROW_H - 4.0),
                                layout_color(field_fill),
                                Some(control_payload()),
                                Some(field_border),
                            );
                            let hide_placeholder = editing_this && text_slice.is_empty();
                            if !hide_placeholder {
                                let display_text = if text_slice.is_empty() {
                                    LabelText::Static(if is_asset_uri {
                                        "(alch:///blob/...)"
                                    } else {
                                        "(empty)"
                                    })
                                } else {
                                    LabelText::Owned(text_slice.to_owned())
                                };
                                view.push_label_bound(
                                    0,
                                    LayoutRect::new(
                                        field_x + 6.0,
                                        ry + 5.0,
                                        (field_w - 12.0).max(8.0),
                                        14.0,
                                    ),
                                    display_text,
                                    layout_color(TEXT),
                                    label_scale(13.0),
                                    Some(MSDF_ADVANCE_SCALE),
                                );
                            }
                            if editing_this {
                                let typed_w = if text_slice.is_empty() {
                                    0.0
                                } else if text_slice.is_ascii() {
                                    measure_ascii_width(
                                        text_slice,
                                        label_scale(13.0) * 12.0,
                                        MSDF_ADVANCE_SCALE,
                                    )
                                } else {
                                    // Approximate width for non-ASCII UTF-8 text (clamped inside field).
                                    text_slice
                                        .chars()
                                        .map(|c| if c.is_ascii() { 7.5 } else { 13.0 })
                                        .sum::<f32>()
                                };
                                let caret_x =
                                    (field_x + 6.0 + typed_w).min(field_x + field_w - 4.0);
                                view.push_rect_bound(
                                    0,
                                    LayoutRect::new(caret_x, ry + 4.0, 2.0, ROW_H - 10.0),
                                    layout_color(ACCENT),
                                    None,
                                    None,
                                );
                            }
                        }
                        m.start_y = ry + ROW_H;
                    }
                    FieldValueKind::TriggerPulse => {
                        let ry = m.start_y;
                        if ry + ROW_H > clip_top && ry < clip_bottom {
                            view.push_label_bound(
                                0,
                                LayoutRect::new(label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
                                LabelText::Static(field.label),
                                layout_color(TEXT),
                                label_scale(14.0),
                                Some(MSDF_ADVANCE_SCALE),
                            );
                            let btn_fill = if hovered_binding == binding {
                                CONTROL_HOT
                            } else {
                                CONTROL_IDLE
                            };
                            view.push_rect_bound(
                                binding,
                                LayoutRect::new(field_x, ry + 1.0, field_w, ROW_H - 4.0),
                                layout_color(btn_fill),
                                Some(control_payload()),
                                Some(ACCENT.packed()),
                            );
                            view.push_label_bound(
                                0,
                                LayoutRect::new(
                                    field_x + 8.0,
                                    ry + 5.0,
                                    (field_w - 12.0).max(8.0),
                                    14.0,
                                ),
                                LabelText::Static("Fire Pulse"),
                                layout_color(ACCENT),
                                label_scale(13.0),
                                Some(MSDF_ADVANCE_SCALE),
                            );
                        }
                        m.start_y = ry + ROW_H;
                    }
                    _ => {
                        let Some((desc, value)) =
                            field_spec_to_property_row(field, binding, &resolved)
                        else {
                            continue;
                        };
                        let row = [PropertyRow { desc: &desc, value }];
                        m.start_y = emit_schema_rows(view, &row, m);
                    }
                }
            }
            y = m.start_y + 4.0;
        }
    }
    // Content height independent of scroll (used for the scroll upper bound).
    y - (clip_top + 4.0 - scroll_y)
}

fn field_spec_to_property_row(
    spec: &'static FieldSpec,
    binding_id: u32,
    value: &PropValue,
) -> Option<(PropertyDescriptor, PropertyValue)> {
    match spec.kind {
        FieldValueKind::F32Range { min, max } => {
            let v = match *value {
                PropValue::F32(f) => f as f64,
                _ => 0.0,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Float {
                        min: min as f64,
                        max: max as f64,
                        decimals: 2,
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Float(v),
            ))
        }
        FieldValueKind::F32Positive => {
            let v = match *value {
                PropValue::F32(f) => f as f64,
                _ => 0.5,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Float {
                        min: 0.5,
                        max: 100.0,
                        decimals: 2,
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Float(v),
            ))
        }
        FieldValueKind::U32Enum { labels } => {
            let idx = match *value {
                PropValue::U32(u) => u as usize,
                _ => 0,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Enum { variants: labels },
                    edit_field_ids: &[],
                },
                PropertyValue::Enum(idx),
            ))
        }
        _ => None,
    }
}

/// Pack Hierarchy window + optional Inspector into prims (panel 0) using a frozen [`FrameViewPair`] (S7).
///
/// Thin wrapper: [`build_lens_view`] → [`pack_paint_to_gpu`] (x0103).
/// Returns how many hierarchy rows were emitted (for scroll UX).
pub fn pack_personal_lens_with_frame(
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
) -> usize {
    pack_personal_lens_with_frame_tier2(state, frame, pending, epoch, out_headers, out_prims, None)
}

/// Same as [`pack_personal_lens_with_frame`], additionally routing non-ASCII labels (e.g. CJK
/// entity names) through the Tier-2 dynamic atlas when provided (S24).
pub fn pack_personal_lens_with_frame_tier2(
    state: &mut SpatialLensState,
    frame: &FrameViewPair,
    pending: &PendingEditOverlay,
    epoch: &EpochViewState,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
    tier2: Option<(
        &mut alchemy_ui_text::Tier2Atlas,
        crate::spatial_lens::Tier2GpuSlot,
    )>,
) -> usize {
    out_headers.clear();
    out_prims.clear();
    if !state.visible {
        return 0;
    }

    // Take view only while building (overlaps `&mut state`). Restore before pack so a
    // pack panic does not drop the reused scratch buffers.
    let mut view = std::mem::take(&mut state.pack_view);
    let row_count = build_lens_view(&mut view, state, frame, pending, epoch);
    state.pack_view = view;
    pack_paint_to_gpu(
        &state.pack_view,
        state.width_px,
        state.height_px,
        0,
        out_prims,
        &mut state.pack_spans,
        tier2,
    );

    out_headers.push(GpuPanelHeader {
        world_matrix: state.world_matrix.to_cols_array_2d(),
        dimensions: [
            state.width_px,
            state.height_px,
            state.width_m,
            state.height_m,
        ],
        prim_start_index: 0,
        prim_count: out_prims.len() as u32,
        lod_level: state.lod_level,
        _pad: 0,
    });
    row_count
}

/// Demo prims for Uber-SDF pipeline tests (no Epoch). Keeps direct GpuUiPrim path.
#[cfg_attr(not(test), allow(dead_code))] // P2-2: 公開API — Uber-SDF demo helper (warn under test if unused)
pub fn pack_demo_panel(
    tick: f64,
    out_headers: &mut Vec<GpuPanelHeader>,
    out_prims: &mut Vec<GpuUiPrim>,
) {
    out_headers.clear();
    out_prims.clear();
    let w = 320.0_f32;
    let h = 180.0_f32;
    let clip = [0.0, 0.0, w, h];
    let shell = shell_rect_inset(w, h);
    out_prims.push(GpuUiPrim {
        rect: shell,
        clip_rect: clip,
        payload: shell_payload(true),
        panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
        color_rgba: SHELL_FILL.packed(),
        border_rgba: SHELL_BORDER.packed(),
        binding_id: 0,
    });
    push_ascii_glyphs(
        out_prims,
        AsciiGlyphBlit {
            panel: 0,
            origin_x: 24.0,
            origin_y: 36.0,
            size_px: 28.0,
            tracking: MSDF_ADVANCE_SCALE,
            clip,
            color_rgba: TEXT.packed(),
            binding_id: 0,
            text: "MSDF",
            flags_override: None,
        },
    );
    out_prims.push(GpuUiPrim {
        rect: [24.0, 80.0, 200.0, 36.0],
        clip_rect: clip,
        payload: pack_direct_number(tick, 3),
        panel_and_kind: pack_panel_kind(0, UiPrimKind::DirectNumber, 0),
        color_rgba: TEXT.packed(),
        border_rgba: pack_rgba8(0, 0, 0, 0),
        binding_id: 1,
    });
    let m = Mat4::from_translation(Vec3::new(0.0, 1.4, -1.5));
    out_headers.push(GpuPanelHeader {
        world_matrix: m.to_cols_array_2d(),
        dimensions: [w, h, 0.64, 0.36],
        prim_start_index: 0,
        prim_count: out_prims.len() as u32,
        lod_level: 0,
        _pad: 0,
    });
}
