//! Component field row emission for Inspector cards (refs, UTF-8/AssetUri text, pulse, schema rows).
//!
//! Guarantees: clips rows to `[clip_top, clip_bottom]` and emits bound paint primitives for each
//! [`FieldSpec`] kind without mutating scene state.
//! Non-guarantees: component card header chrome or Transform/Name rows (see `emit`).

use alchemy_client_core::pending_edits::PendingEditOverlay;
use alchemy_shared_sim::{FieldSpec, FieldValueKind, PropValue};

use super::super::super::binding::{
    comp_field_binding, COMP_FIELD_SUB_CLEAR, COMP_FIELD_SUB_PRIMARY,
};
use super::super::super::frame_view::{resolve_component_field, FrameViewPair, InspectorDraft};
use super::super::super::glass::{
    control_payload, ACCENT, CONTROL_DANGER, CONTROL_HOT, CONTROL_IDLE, FIELD_FOCUS, FIELD_IDLE,
    MUTED, ROW_SELECT, TEXT,
};
use super::super::super::msdf::{measure_ascii_width, MSDF_ADVANCE_SCALE};
use super::super::super::property_schema::{
    emit_schema_rows, PropertyDescriptor, PropertyKind, PropertyRow, PropertyValue,
    SchemaLayoutMetrics, DEFAULT_LABEL_W,
};
use super::super::layout::{label_scale, layout_color, ROW_H};
use super::super::state::RefBindPending;
use crate::system_ui::paint::{AdaptedViewBuilder, LabelText};
use crate::system_ui::Rect as LayoutRect;

pub(super) struct ComponentFieldRowCtx<'a> {
    pub frame: &'a FrameViewPair,
    pub pending: &'a PendingEditOverlay,
    pub draft: Option<&'a InspectorDraft>,
    pub entity_id: u32,
    pub component_id: u64,
    pub comp_index: usize,
    pub field_index: usize,
    pub field: &'static FieldSpec,
    pub label_x: f32,
    pub field_x: f32,
    pub field_w: f32,
    pub clip_top: f32,
    pub clip_bottom: f32,
    pub border: u32,
    pub hovered_binding: u32,
    pub name_editing: bool,
    pub ref_bind_pending: Option<RefBindPending>,
}

pub(super) fn push_component_field_row(
    view: &mut AdaptedViewBuilder<'_>,
    m: &mut SchemaLayoutMetrics,
    ctx: &ComponentFieldRowCtx<'_>,
) {
    let binding = comp_field_binding(
        ctx.comp_index as u16,
        ctx.field_index as u16,
        COMP_FIELD_SUB_PRIMARY,
    );
    let resolved = resolve_component_field(
        &ctx.frame.scene,
        ctx.pending,
        ctx.draft,
        ctx.entity_id,
        ctx.component_id,
        ctx.field,
    );
    match ctx.field.kind {
        FieldValueKind::EntityRef | FieldValueKind::ComponentRef { .. } => {
            push_ref_field_row(view, m, ctx, binding, &resolved);
        }
        FieldValueKind::Utf8Text | FieldValueKind::AssetUri => {
            push_text_field_row(view, m, ctx, binding, &resolved);
        }
        FieldValueKind::TriggerPulse => {
            push_trigger_pulse_row(view, m, ctx, binding);
        }
        _ => {
            let Some((desc, value)) = field_spec_to_property_row(ctx.field, binding, &resolved)
            else {
                return;
            };
            let row = [PropertyRow { desc: &desc, value }];
            m.start_y = emit_schema_rows(view, &row, *m);
        }
    }
}

fn push_ref_field_row(
    view: &mut AdaptedViewBuilder<'_>,
    m: &mut SchemaLayoutMetrics,
    ctx: &ComponentFieldRowCtx<'_>,
    binding: u32,
    resolved: &PropValue,
) {
    let ry = m.start_y;
    let is_comp_ref = matches!(ctx.field.kind, FieldValueKind::ComponentRef { .. });
    let is_pending_this = ctx.ref_bind_pending.is_some_and(|p| {
        p.owner_entity_id == ctx.entity_id
            && p.component_id == ctx.component_id
            && p.field_id == ctx.field.field_id
    });
    if ry + ROW_H > ctx.clip_top && ry < ctx.clip_bottom {
        let clear_b = comp_field_binding(
            ctx.comp_index as u16,
            ctx.field_index as u16,
            COMP_FIELD_SUB_CLEAR,
        );
        view.push_label_bound(
            0,
            LayoutRect::new(ctx.label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
            LabelText::Static(ctx.field.label),
            layout_color(TEXT),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let clr_w = 34.0;
        let gap = 4.0;
        let bind_w = (ctx.field_w - clr_w - gap).max(40.0);
        let bind_fill = if is_pending_this {
            ROW_SELECT
        } else if ctx.hovered_binding == binding {
            CONTROL_HOT
        } else {
            FIELD_IDLE
        };
        let bind_border = if is_pending_this {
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
        let val_color = layout_color(if is_pending_this { ACCENT } else { TEXT });
        let val_rect = LayoutRect::new(ctx.field_x + 6.0, ry + 5.0, (bind_w - 10.0).max(8.0), 14.0);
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
            match *resolved {
                PropValue::ComponentRef(cid) if cid != 0 => {
                    view.push_label_bound(
                        0,
                        LayoutRect::new(ctx.field_x + 6.0, ry + 5.0, 20.0, 14.0),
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
                            ctx.field_x + 26.0,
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
            match *resolved {
                PropValue::EntityRef(id) if id != 0 => {
                    view.push_label_bound(
                        0,
                        LayoutRect::new(ctx.field_x + 6.0, ry + 5.0, 12.0, 14.0),
                        LabelText::Static("#"),
                        val_color,
                        label_scale(13.0),
                        Some(MSDF_ADVANCE_SCALE),
                    );
                    view.push_direct_number(
                        0,
                        LayoutRect::new(
                            ctx.field_x + 18.0,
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

fn push_text_field_row(
    view: &mut AdaptedViewBuilder<'_>,
    m: &mut SchemaLayoutMetrics,
    ctx: &ComponentFieldRowCtx<'_>,
    binding: u32,
    resolved: &PropValue,
) {
    let ry = m.start_y;
    let is_asset_uri = matches!(ctx.field.kind, FieldValueKind::AssetUri);
    if ry + ROW_H > ctx.clip_top && ry < ctx.clip_bottom {
        let editing_this = ctx.name_editing
            && matches!(
                ctx.draft,
                Some(InspectorDraft::Text {
                    entity_id: d_eid,
                    component_id: Some(d_cid),
                    field_id: d_fid,
                    ..
                }) if *d_eid == ctx.entity_id
                    && *d_cid == ctx.component_id
                    && *d_fid == ctx.field.field_id
            );
        let text_slice = match resolved {
            PropValue::Bytes(b) => std::str::from_utf8(b).unwrap_or(""),
            _ => "",
        };
        view.push_label_bound(
            0,
            LayoutRect::new(ctx.label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
            LabelText::Static(ctx.field.label),
            layout_color(TEXT),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let field_fill = if editing_this {
            FIELD_FOCUS
        } else if ctx.hovered_binding == binding {
            CONTROL_HOT
        } else {
            FIELD_IDLE
        };
        let field_border = if editing_this {
            ACCENT.packed()
        } else {
            ctx.border
        };
        view.push_rect_bound(
            binding,
            LayoutRect::new(ctx.field_x, ry + 1.0, ctx.field_w, ROW_H - 4.0),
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
                    ctx.field_x + 6.0,
                    ry + 5.0,
                    (ctx.field_w - 12.0).max(8.0),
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
                measure_ascii_width(text_slice, label_scale(13.0) * 12.0, MSDF_ADVANCE_SCALE)
            } else {
                // Approximate width for non-ASCII UTF-8 text (clamped inside field).
                text_slice
                    .chars()
                    .map(|c| if c.is_ascii() { 7.5 } else { 13.0 })
                    .sum::<f32>()
            };
            let caret_x = (ctx.field_x + 6.0 + typed_w).min(ctx.field_x + ctx.field_w - 4.0);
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

fn push_trigger_pulse_row(
    view: &mut AdaptedViewBuilder<'_>,
    m: &mut SchemaLayoutMetrics,
    ctx: &ComponentFieldRowCtx<'_>,
    binding: u32,
) {
    let ry = m.start_y;
    if ry + ROW_H > ctx.clip_top && ry < ctx.clip_bottom {
        view.push_label_bound(
            0,
            LayoutRect::new(ctx.label_x, ry + 5.0, DEFAULT_LABEL_W, ROW_H - 10.0),
            LabelText::Static(ctx.field.label),
            layout_color(TEXT),
            label_scale(14.0),
            Some(MSDF_ADVANCE_SCALE),
        );
        let btn_fill = if ctx.hovered_binding == binding {
            CONTROL_HOT
        } else {
            CONTROL_IDLE
        };
        view.push_rect_bound(
            binding,
            LayoutRect::new(ctx.field_x, ry + 1.0, ctx.field_w, ROW_H - 4.0),
            layout_color(btn_fill),
            Some(control_payload()),
            Some(ACCENT.packed()),
        );
        view.push_label_bound(
            0,
            LayoutRect::new(
                ctx.field_x + 8.0,
                ry + 5.0,
                (ctx.field_w - 12.0).max(8.0),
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
        FieldValueKind::Bool => {
            let b = match *value {
                PropValue::Bool(v) => v,
                _ => false,
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Bool,
                    edit_field_ids: &[],
                },
                PropertyValue::Bool(b),
            ))
        }
        FieldValueKind::F32x4 { labels, .. } => {
            let v = match *value {
                PropValue::F32x4(a) => [a[0] as f64, a[1] as f64, a[2] as f64, a[3] as f64],
                _ => [0.0; 4],
            };
            Some((
                PropertyDescriptor {
                    binding_base: binding_id,
                    label: spec.label,
                    kind: PropertyKind::Vec4 {
                        decimals: 2,
                        axis_labels: labels,
                    },
                    edit_field_ids: &[],
                },
                PropertyValue::Vec4(v),
            ))
        }
        _ => None,
    }
}
