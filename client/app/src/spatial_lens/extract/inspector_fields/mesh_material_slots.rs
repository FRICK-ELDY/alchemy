//! Per-submesh `MeshRenderer` material slot rows (`MESH_RENDERER_MATERIALS` · s-1103).
//!
//! Guarantees:
//! - Emits `Material[0..N]` reference rows with structured [`InspectorSection::MeshMaterialSlot`]
//!   bindings (`Primary` for `s-905` reference grab application, `Clear` for `Clr` reset) and an
//!   `+ Add Slot` button while `N < MAX_MESH_MATERIAL_SLOTS`.
//! - Highlights rows only when the held reference grab is compatible with `ComponentRole::Material`.
//! - Clips all emitted rows to `[clip_top, clip_bottom]` without mutating scene state.
//!
//! Non-guarantees:
//! - Applying edits on click (see `extract::state::click_component` / `extract::state::ref_bind`).

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_protocol::{
    decode_component_ref_list, edit_field_id, encode_component_ref_list, MAX_MESH_MATERIAL_SLOTS,
};
use alchemy_shared_sim::{lookup_field_spec, ComponentRole, FieldValueKind, PropValue, SceneStore};

use super::super::super::binding::{
    mesh_material_slot_binding, COMP_FIELD_SUB_CLEAR, COMP_FIELD_SUB_PRIMARY,
    MESH_MATERIAL_SLOT_SUB_ADD,
};
use super::super::super::frame_view::{resolve_component_field, InspectorDraft};
use super::super::super::glass::{
    control_payload, ACCENT, CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE, FIELD_IDLE, MUTED,
    ROW_SELECT, TEXT,
};
use super::super::super::msdf::MSDF_ADVANCE_SCALE;
use super::super::super::property_schema::{SchemaLayoutMetrics, DEFAULT_LABEL_W};
use super::super::layout::{label_scale, layout_color, ROW_H};
use super::component_field::ComponentFieldRowCtx;
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

/// Static labels for the 16 bounded material slots (`0..MAX_MESH_MATERIAL_SLOTS`).
const SLOT_LABELS: [&str; MAX_MESH_MATERIAL_SLOTS] = [
    "Material[0]",
    "Material[1]",
    "Material[2]",
    "Material[3]",
    "Material[4]",
    "Material[5]",
    "Material[6]",
    "Material[7]",
    "Material[8]",
    "Material[9]",
    "Material[10]",
    "Material[11]",
    "Material[12]",
    "Material[13]",
    "Material[14]",
    "Material[15]",
];

/// Resolve the current `MESH_RENDERER_MATERIALS` slot vector for `(entity_id, component_id)`
/// through the `SceneStore` + `PendingEditOverlay` + `InspectorDraft` overlay stack.
pub(in super::super) fn resolve_mesh_material_slots(
    scene: &SceneStore,
    pending: &PendingEditOverlay,
    draft: Option<&InspectorDraft>,
    entity_id: u32,
    component_id: u64,
) -> Vec<u64> {
    let Some(spec) = lookup_field_spec(edit_field_id::MESH_RENDERER_MATERIALS) else {
        return Vec::new();
    };
    let resolved = resolve_component_field(scene, pending, draft, entity_id, component_id, spec);
    match resolved {
        PropValue::Bytes(raw) => decode_component_ref_list(&raw).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Encode `slots` into `PropValue::Bytes` after validating slot bounds (fail-closed).
pub(in super::super) fn encode_mesh_material_slots_value(slots: &[u64]) -> Option<PropValue> {
    encode_component_ref_list(slots).map(PropValue::Bytes)
}

pub(super) fn push_mesh_material_slots_rows(
    view: &mut AdaptedViewBuilder<'_>,
    m: &mut SchemaLayoutMetrics,
    ctx: &ComponentFieldRowCtx<'_>,
) {
    let slots = resolve_mesh_material_slots(
        &ctx.frame.scene,
        ctx.pending,
        ctx.draft,
        ctx.entity_id,
        ctx.component_id,
    );
    let display_count = slots.len().clamp(1, MAX_MESH_MATERIAL_SLOTS);
    let is_compatible = ctx.held_ref.is_some_and(|h| {
        h.payload.accepts_field(
            &ctx.frame.scene,
            FieldValueKind::ComponentRef {
                accepts: Some(ComponentRole::Material),
            },
        )
    });
    let is_incompatible = ctx.held_ref.is_some() && !is_compatible;

    for (slot_idx, &slot_label) in SLOT_LABELS.iter().enumerate().take(display_count) {
        let ry = m.start_y;
        let cid = slots.get(slot_idx).copied().unwrap_or(0);
        if ry + ROW_H > ctx.clip_top && ry < ctx.clip_bottom {
            let binding = mesh_material_slot_binding(
                ctx.comp_index as u16,
                slot_idx as u16,
                COMP_FIELD_SUB_PRIMARY,
            );
            let clear_b = mesh_material_slot_binding(
                ctx.comp_index as u16,
                slot_idx as u16,
                COMP_FIELD_SUB_CLEAR,
            );
            view.push_label_bound(
                0,
                LayoutRect::new(ctx.label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
                LabelText::Static(slot_label),
                layout_color(if is_incompatible { MUTED } else { TEXT }),
                label_scale(14.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            let show_add = slot_idx + 1 == display_count && display_count < MAX_MESH_MATERIAL_SLOTS;
            let clr_w = 34.0;
            let add_w = if show_add { 22.0 } else { 0.0 };
            let gap = 4.0;
            let trailing_w = clr_w + gap + if show_add { add_w + gap } else { 0.0 };
            let bind_w = (ctx.field_w - trailing_w).max(40.0);
            let bind_fill = if is_compatible {
                if ctx.hovered_binding == binding {
                    CONTROL_HOT
                } else {
                    ROW_SELECT
                }
            } else if is_incompatible {
                FIELD_IDLE
            } else if ctx.hovered_binding == binding {
                CONTROL_HOT
            } else {
                FIELD_IDLE
            };
            let bind_border = if is_compatible {
                ACCENT.packed()
            } else {
                ctx.border
            };
            view.push_rect_bound(
                binding,
                LayoutRect::new(ctx.field_x, ry + 1.0, bind_w, ROW_H - 4.0),
                layout_color(bind_fill),
                Some(control_payload()),
                Some(bind_border),
            );
            let val_color = layout_color(if is_compatible {
                ACCENT
            } else if is_incompatible {
                MUTED
            } else {
                TEXT
            });
            let val_rect =
                LayoutRect::new(ctx.field_x + 6.0, ry + 5.0, (bind_w - 10.0).max(8.0), 14.0);
            if cid != 0 {
                view.push_label_bound(
                    0,
                    LayoutRect::new(ctx.field_x + 6.0, ry + 5.0, 20.0, 14.0),
                    LabelText::Static("C#"),
                    val_color,
                    label_scale(13.0),
                    Some(MSDF_ADVANCE_SCALE),
                );
                view.push_direct_number(
                    0,
                    LayoutRect::new(ctx.field_x + 26.0, ry + 5.0, (bind_w - 30.0).max(8.0), 14.0),
                    val_color,
                    cid as f64,
                    0,
                );
            } else {
                view.push_label_bound(
                    0,
                    val_rect,
                    LabelText::Static("None"),
                    layout_color(MUTED),
                    label_scale(13.0),
                    Some(MSDF_ADVANCE_SCALE),
                );
            }
            let clr_x = ctx.field_x + bind_w + gap;
            let clr_fill = if ctx.hovered_binding == clear_b {
                CONTROL_DANGER
            } else {
                CONTROL_IDLE
            };
            view.push_rect_bound(
                clear_b,
                LayoutRect::new(clr_x, ry + 1.0, clr_w, ROW_H - 4.0),
                layout_color(clr_fill),
                Some(control_payload()),
                Some(ctx.border),
            );
            view.push_label_bound(
                0,
                LayoutRect::new(clr_x + 6.0, ry + 5.0, clr_w - 8.0, 14.0),
                LabelText::Static("Clr"),
                layout_color(TEXT),
                label_scale(12.0),
                Some(MSDF_ADVANCE_SCALE),
            );
            if show_add {
                let add_b = mesh_material_slot_binding(
                    ctx.comp_index as u16,
                    display_count as u16,
                    MESH_MATERIAL_SLOT_SUB_ADD,
                );
                let add_x = clr_x + clr_w + gap;
                let add_fill = if ctx.hovered_binding == add_b {
                    CONTROL_HOT
                } else {
                    CONTROL_IDLE
                };
                view.push_rect_bound(
                    add_b,
                    LayoutRect::new(add_x, ry + 1.0, add_w, ROW_H - 4.0),
                    layout_color(add_fill),
                    Some(control_payload()),
                    Some(ctx.border),
                );
                view.push_label_bound(
                    0,
                    LayoutRect::new(add_x + 6.0, ry + 5.0, add_w - 8.0, 14.0),
                    LabelText::Static("+"),
                    layout_color(TEXT),
                    label_scale(13.0),
                    Some(MSDF_ADVANCE_SCALE),
                );
            }
        }
        m.start_y = ry + ROW_H;
    }
}
