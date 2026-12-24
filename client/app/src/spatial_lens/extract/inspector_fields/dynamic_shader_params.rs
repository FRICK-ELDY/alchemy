//! Dynamic Inspector row generation for `Material` Dual-AST shader parameters (`ShaderParamSchema` · s-1050).
//!
//! Guarantees:
//! - Resolves the `Material` component's `MATERIAL_SHADER_REF` (`Draft > Pending > Published`)
//!   fail-closed under `ComponentRole::Shader` and extracts [`ShaderParamSchema`] when `Mode == DualAst`.
//! - Emits clipped `Float`, `Color` (R/G/B/A), `Vec4` (X/Y/Z/W), and `Texture2D ComponentRef`
//!   rows in canonical schema order with structured [`InspectorSection::DynamicShaderParam`] bindings.
//! - Highlights `Texture2D` rows when the user holds a compatible `ComponentRole::Texture` grab (`s-905`).
//!
//! Non-guarantees:
//! - Scrub draft updates or click/commit dispatch (see `extract::state::dynamic_param_scrub`).

#![forbid(unsafe_code)]

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    lookup_field_spec, resolve_component_ref_by_role, resolve_effective_param_value,
    resolve_effective_texture_ref, ComponentId, ComponentKind, ComponentRole, EntityId,
    FieldValueKind, MaterialDynamicParams, PropValue, SceneStore, ShaderGraph, ShaderMode,
    ShaderParamDecl, ShaderParamSchema, ShaderTextureDecl, ShaderValueType,
    SHADER_ROOT_SCHEMA_VERSION_V1,
};

use super::super::super::binding::{
    dynamic_shader_param_binding, dynamic_shader_tex_binding, COMP_FIELD_SUB_CLEAR,
    COMP_FIELD_SUB_PRIMARY,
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

/// Resolve the [`ShaderParamSchema`] for a `Material` component's referenced Dual-AST `ShaderRoot`
/// (fail-closed to `None` when unset, invalid, non-DualAst, or failing ShaderGraph validation).
#[must_use]
pub(in super::super) fn resolve_material_shader_schema(
    scene: &SceneStore,
    pending: &PendingEditOverlay,
    draft: Option<&InspectorDraft>,
    entity_id: EntityId,
    component_id: ComponentId,
) -> Option<ShaderParamSchema> {
    let spec_shader_ref = lookup_field_spec(edit_field_id::MATERIAL_SHADER_REF)?;
    let shader_ref = match resolve_component_field(
        scene,
        pending,
        draft,
        entity_id,
        component_id,
        spec_shader_ref,
    ) {
        PropValue::ComponentRef(r) => r,
        _ => 0,
    };
    if shader_ref == 0 {
        return None;
    }
    let shader_cid = resolve_component_ref_by_role(scene, Some(ComponentRole::Shader), shader_ref)?;
    let shader_rec = scene.component(shader_cid)?;
    if shader_rec.kind != ComponentKind::ShaderRoot {
        return None;
    }
    let spec_ver = lookup_field_spec(edit_field_id::SHADER_ROOT_SCHEMA_VERSION)?;
    let schema_ver = match resolve_component_field(
        scene,
        pending,
        draft,
        shader_rec.owner,
        shader_cid,
        spec_ver,
    ) {
        PropValue::U32(v) => v,
        _ => return None,
    };
    if schema_ver != SHADER_ROOT_SCHEMA_VERSION_V1 {
        return None;
    }
    let spec_mode = lookup_field_spec(edit_field_id::SHADER_ROOT_MODE)?;
    let mode_raw = match resolve_component_field(
        scene,
        pending,
        draft,
        shader_rec.owner,
        shader_cid,
        spec_mode,
    ) {
        PropValue::U32(m) => m,
        _ => return None,
    };
    if ShaderMode::from_u32(mode_raw) != Some(ShaderMode::DualAst) {
        return None;
    }
    let graph = ShaderGraph::from_scene_store(scene, shader_cid)?;
    Some(graph.param_schema)
}

/// Resolve the current [`MaterialDynamicParams`] for `(entity_id, component_id)` through the
/// 4-tier overlay (`Draft > Pending > Published > Default`), failing closed to empty on bad bytes.
#[must_use]
pub(in super::super) fn resolve_material_dynamic_params(
    scene: &SceneStore,
    pending: &PendingEditOverlay,
    draft: Option<&InspectorDraft>,
    entity_id: EntityId,
    component_id: ComponentId,
) -> MaterialDynamicParams {
    // Fast path: when the active draft targets this exact `Material`, apply the draft value
    // directly onto `base_params` without an intermediate `ADPM` encode/decode round-trip.
    if let Some(InspectorDraft::DynamicShaderParam {
        entity_id: d_eid,
        component_id: d_cid,
        param_name,
        value_type,
        current_value,
        base_params,
        ..
    }) = draft
    {
        if *d_eid == entity_id && *d_cid == component_id {
            let mut merged = base_params.clone();
            let dyn_val = match value_type {
                ShaderValueType::Float => Some(alchemy_shared_sim::DynamicParamValue::Float(
                    current_value[0],
                )),
                ShaderValueType::Color => {
                    Some(alchemy_shared_sim::DynamicParamValue::Color(*current_value))
                }
                ShaderValueType::Vec4 => {
                    Some(alchemy_shared_sim::DynamicParamValue::Vec4(*current_value))
                }
                _ => None,
            };
            if let Some(val) = dyn_val {
                let _ = merged.set(param_name.as_str(), val);
            }
            return merged;
        }
    }
    let Some(spec) = lookup_field_spec(edit_field_id::MATERIAL_DYNAMIC_PARAMS) else {
        return MaterialDynamicParams::default();
    };
    match resolve_component_field(scene, pending, None, entity_id, component_id, spec) {
        PropValue::Bytes(raw) => MaterialDynamicParams::decode(&raw).unwrap_or_default(),
        _ => MaterialDynamicParams::default(),
    }
}

/// Emit dynamic `Float` / `Color` / `Vec4` / `Texture2D` rows for a `Material` referencing a
/// Dual-AST `ShaderRoot` (s-1050). Emits nothing when no Dual-AST schema is active.
pub(super) fn push_dynamic_shader_params_rows(
    view: &mut AdaptedViewBuilder<'_>,
    m: &mut SchemaLayoutMetrics,
    ctx: &ComponentFieldRowCtx<'_>,
) {
    let Some(schema) = resolve_material_shader_schema(
        &ctx.frame.scene,
        ctx.pending,
        ctx.draft,
        ctx.entity_id,
        ctx.component_id,
    ) else {
        return;
    };
    if schema.is_empty() {
        return;
    }
    let overrides = resolve_material_dynamic_params(
        &ctx.frame.scene,
        ctx.pending,
        ctx.draft,
        ctx.entity_id,
        ctx.component_id,
    );

    for (idx, decl) in schema.params.iter().enumerate() {
        push_value_param_row(view, m, ctx, idx as u16, decl, &overrides);
    }
    for (idx, decl) in schema.textures.iter().enumerate() {
        push_texture_param_row(view, m, ctx, idx as u16, decl, &overrides);
    }
}

fn push_value_param_row(
    view: &mut AdaptedViewBuilder<'_>,
    m: &mut SchemaLayoutMetrics,
    ctx: &ComponentFieldRowCtx<'_>,
    param_idx: u16,
    decl: &ShaderParamDecl,
    overrides: &MaterialDynamicParams,
) {
    let ry = m.start_y;
    let vals = resolve_effective_param_value(decl, overrides);
    if ry + ROW_H > ctx.clip_top && ry < ctx.clip_bottom {
        view.push_label_bound(
            0,
            LayoutRect::new(ctx.label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
            LabelText::Owned(decl.name.clone()),
            layout_color(TEXT),
            label_scale(ROW_H - 8.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        match decl.value_type {
            ShaderValueType::Float => {
                let binding = dynamic_shader_param_binding(ctx.comp_index as u16, param_idx, 0);
                let fill = if ctx.hovered_binding == binding {
                    CONTROL_HOT
                } else {
                    FIELD_IDLE
                };
                let rect = LayoutRect::new(ctx.field_x, ry + 2.0, ctx.field_w, ROW_H - 4.0);
                view.push_rect_bound(binding, rect, layout_color(fill), None, None);
                view.push_direct_number(binding, rect, layout_color(TEXT), f64::from(vals[0]), 2);
            }
            ShaderValueType::Color | ShaderValueType::Vec4 => {
                let tags = if decl.value_type == ShaderValueType::Color {
                    ["R", "G", "B", "A"]
                } else {
                    ["X", "Y", "Z", "W"]
                };
                let axis_gap = 4.0;
                let cell_w = ((ctx.field_w - axis_gap * 3.0) / 4.0).max(20.0);
                let tag_w = 14.0;
                for (lane, &tag) in tags.iter().enumerate() {
                    let binding =
                        dynamic_shader_param_binding(ctx.comp_index as u16, param_idx, lane as u8);
                    let cx = ctx.field_x + (lane as f32) * (cell_w + axis_gap);
                    let fill = if ctx.hovered_binding == binding {
                        CONTROL_HOT
                    } else {
                        FIELD_IDLE
                    };
                    view.push_rect_bound(
                        binding,
                        LayoutRect::new(cx, ry + 2.0, cell_w, ROW_H - 4.0),
                        layout_color(fill),
                        None,
                        None,
                    );
                    view.push_label_bound(
                        0,
                        LayoutRect::new(cx + 2.0, ry + 5.0, tag_w, ROW_H - 10.0),
                        LabelText::Static(tag),
                        layout_color(TEXT),
                        label_scale(ROW_H - 8.0) * 0.80,
                        Some(MSDF_ADVANCE_SCALE),
                    );
                    let num_w = (cell_w - tag_w - 4.0).max(8.0);
                    view.push_direct_number(
                        binding,
                        LayoutRect::new(cx + tag_w + 2.0, ry + 2.0, num_w, ROW_H - 4.0),
                        layout_color(TEXT),
                        f64::from(vals[lane]),
                        2,
                    );
                }
            }
            _ => {}
        }
    }
    m.start_y = ry + ROW_H;
}

fn push_texture_param_row(
    view: &mut AdaptedViewBuilder<'_>,
    m: &mut SchemaLayoutMetrics,
    ctx: &ComponentFieldRowCtx<'_>,
    tex_idx: u16,
    decl: &ShaderTextureDecl,
    overrides: &MaterialDynamicParams,
) {
    let ry = m.start_y;
    let tex_kind = FieldValueKind::ComponentRef {
        accepts: Some(ComponentRole::Texture),
    };
    let is_compatible = ctx
        .held_ref
        .is_some_and(|h| h.payload.accepts_field(&ctx.frame.scene, tex_kind));
    let is_incompatible = ctx.held_ref.is_some() && !is_compatible;
    if ry + ROW_H > ctx.clip_top && ry < ctx.clip_bottom {
        let primary_b =
            dynamic_shader_tex_binding(ctx.comp_index as u16, tex_idx, COMP_FIELD_SUB_PRIMARY);
        let clear_b =
            dynamic_shader_tex_binding(ctx.comp_index as u16, tex_idx, COMP_FIELD_SUB_CLEAR);
        view.push_label_bound(
            0,
            LayoutRect::new(ctx.label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
            LabelText::Owned(decl.name.clone()),
            layout_color(if is_incompatible { MUTED } else { TEXT }),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let clr_w = 34.0;
        let gap = 4.0;
        let bind_w = (ctx.field_w - clr_w - gap).max(40.0);
        let bind_fill = if is_compatible {
            if ctx.hovered_binding == primary_b {
                CONTROL_HOT
            } else {
                ROW_SELECT
            }
        } else if is_incompatible {
            FIELD_IDLE
        } else if ctx.hovered_binding == primary_b {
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
            primary_b,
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
        let tex_cid = resolve_effective_texture_ref(decl, overrides);
        if tex_cid != 0 {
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
                tex_cid as f64,
                0,
            );
        } else {
            view.push_label_bound(
                0,
                LayoutRect::new(ctx.field_x + 6.0, ry + 5.0, (bind_w - 10.0).max(8.0), 14.0),
                LabelText::Static("None"),
                val_color,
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
            LayoutRect::new(clr_x + 5.0, ry + 5.0, clr_w - 8.0, 14.0),
            LabelText::Static("Clr"),
            layout_color(MUTED),
            label_scale(13.0),
            Some(MSDF_ADVANCE_SCALE),
        );
    }
    m.start_y = ry + ROW_H;
}
