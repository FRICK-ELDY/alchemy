//! Single-layer `SceneStore` + `UixEngine` host for a Dash UIX layer (`chrome` / `page` / `popup`).
//!
//! Guarantees:
//! - Builds an independent local `SceneStore` canvas (`UixPoseSource::Fixed`) using real
//!   `world_ui` UIX components (`Canvas`, `RectTransform`, `Image`, `Text`, `Button`,
//!   `TextField`, `ModalOverlay`) and executes `UixEngine::sync_with_volatile` on rebuild.
//! - Resolves pointer/ray hits directly from `UixEngine`'s baked `BakedCanvas::widgets`
//!   (honoring `ModalBackdrop` ray-blocking and `Mask` clips) and maps `ComponentId` back
//!   to `WidgetId`.
//! - Secret password fields (`HomePassword`, `HomePasswordConfirm`) set `TEXT_FIELD_IS_PASSWORD`
//!   and never attach IME preedit (P0-1).
//! - Zero panics, zero `unwrap()`/`expect()`, bounded node count under `MAX_NODES_PER_CANVAS`.
//!
//! Non-guarantees:
//! - Cross-layer Z-ordering (composed by `DashUixPages` and `SystemUi::hit_test_with_rect`).

use std::collections::BTreeMap;

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{ComponentId, ComponentKind, EntityId, PropValue, SceneStore};
use alchemy_ui_core::PaintKind;
use alchemy_ui_text::Tier2Atlas;
use glam::Mat4;

#[cfg(test)]
use crate::spatial_lens::prim::GpuUiPrim;
use crate::spatial_lens::Tier2GpuSlot;
use crate::world_ui::{
    UixEngine, UixPoseSource, WorldUiHoverState, WorldUiVolatileState, WorldUiWidgetKind,
    MAX_NODES_PER_CANVAS,
};

use super::super::super::layout::WidgetId;
use super::super::uix_layer::DashLayer;
use super::super::DashState;
use super::layer_bindings::{
    alloc_cid, attach_comp, attach_rect, is_full_canvas_modal_backdrop, set_prop, spawn_node,
    text_field_binding,
};

const CANVAS_ENTITY_ID: EntityId = 1;
const CANVAS_COMPONENT_ID: ComponentId = 10;

/// Independent `SceneStore` + `UixEngine` host for one Dash UIX layer.
pub(super) struct UixLayerHost {
    scene: SceneStore,
    engine: UixEngine,
    volatile: WorldUiVolatileState,
    widget_map: BTreeMap<ComponentId, WidgetId>,
    sync_epoch: u64,
    active: bool,
}

impl Default for UixLayerHost {
    fn default() -> Self {
        Self::new()
    }
}

impl UixLayerHost {
    pub(super) fn new() -> Self {
        Self {
            scene: SceneStore::new(),
            engine: UixEngine::new(),
            volatile: WorldUiVolatileState::new(),
            widget_map: BTreeMap::new(),
            sync_epoch: 0,
            active: false,
        }
    }

    pub(super) fn clear(&mut self) {
        self.active = false;
        self.scene = SceneStore::new();
        self.engine = UixEngine::new();
        self.widget_map.clear();
        self.volatile = WorldUiVolatileState::new();
    }

    #[inline]
    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    #[cfg(test)]
    #[inline]
    pub(super) fn baked_prim_count(&self) -> usize {
        self.engine.canvases().first().map_or(0, |c| c.prims.len())
    }

    #[cfg(test)]
    #[inline]
    pub(super) fn baked_widget_count(&self) -> usize {
        self.engine
            .canvases()
            .first()
            .map_or(0, |c| c.widgets.len())
    }

    #[cfg(test)]
    #[inline]
    pub(super) fn baked_prims(&self) -> &[GpuUiPrim] {
        self.engine
            .canvases()
            .first()
            .map_or(&[][..], |c| c.prims.as_slice())
    }

    pub(super) fn sync_layer(
        &mut self,
        state: &DashState,
        layer: &DashLayer,
        tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        if layer.paint.prims.is_empty() && layer.hits.is_empty() {
            self.clear();
            return;
        }

        // Vary the initial `lamport` within `1..=1024` (far below `MAX_LAMPORT_DRIFT = 2^20`)
        // so consecutive rebuilds with identical op counts always produce a distinct
        // `(mutation_rev, len, max_lamport)` signature in `UixEngine::compute_scene_sig`.
        self.sync_epoch = self.sync_epoch.wrapping_add(1);
        let mut store = SceneStore::new();
        let mut lamport: u64 = 1 + (self.sync_epoch % 1024);
        let mut next_eid: EntityId = 2;
        let mut next_cid: ComponentId = 100;
        let mut widget_map = BTreeMap::new();
        let mut focused_tf: Option<(EntityId, ComponentId, bool)> = None;

        let res_x = state.canvas_w.max(64.0);
        let res_y = state.canvas_h.max(64.0);

        spawn_node(&mut store, CANVAS_ENTITY_ID, None, &mut lamport);
        attach_comp(
            &mut store,
            CANVAS_COMPONENT_ID,
            CANVAS_ENTITY_ID,
            ComponentKind::Canvas,
            &mut lamport,
        );
        set_prop(
            &mut store,
            CANVAS_COMPONENT_ID,
            edit_field_id::UI_CANVAS_RES_X,
            PropValue::F32(res_x),
            &mut lamport,
        );
        set_prop(
            &mut store,
            CANVAS_COMPONENT_ID,
            edit_field_id::UI_CANVAS_RES_Y,
            PropValue::F32(res_y),
            &mut lamport,
        );
        set_prop(
            &mut store,
            CANVAS_COMPONENT_ID,
            edit_field_id::UI_CANVAS_BG_COLOR,
            PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
            &mut lamport,
        );
        set_prop(
            &mut store,
            CANVAS_COMPONENT_ID,
            edit_field_id::UI_CANVAS_INTERACTABLE,
            PropValue::Bool(true),
            &mut lamport,
        );

        let hit_budget = layer.hits.len().min(MAX_NODES_PER_CANVAS.saturating_sub(2));
        let visual_budget = MAX_NODES_PER_CANVAS
            .saturating_sub(2)
            .saturating_sub(hit_budget);

        // 1. Emit visual primitives (Rect / GlyphRun labels) into UIX nodes.
        let mut visual_nodes = 0usize;
        for (prim, meta) in layer.paint.prims.iter().zip(layer.meta.iter()) {
            if visual_nodes >= visual_budget {
                break;
            }
            let [x, y, w, h] = prim.rect;
            if !x.is_finite() || !y.is_finite() || w <= 0.0 || h <= 0.0 {
                continue;
            }
            let eid = next_eid;
            next_eid = next_eid.saturating_add(1);
            spawn_node(&mut store, eid, Some(CANVAS_ENTITY_ID), &mut lamport);
            attach_rect(&mut store, eid, [x, y, w, h], &mut next_cid, &mut lamport);

            let rgba = prim.color.rgba;
            match prim.kind {
                PaintKind::Rect => {
                    let icid = alloc_cid(&mut next_cid);
                    attach_comp(&mut store, icid, eid, ComponentKind::Image, &mut lamport);
                    set_prop(
                        &mut store,
                        icid,
                        edit_field_id::UI_IMAGE_COLOR,
                        PropValue::F32x4(rgba),
                        &mut lamport,
                    );
                }
                PaintKind::GlyphRun => {
                    if let Some(label) = meta.label.as_ref() {
                        let tcid = alloc_cid(&mut next_cid);
                        attach_comp(&mut store, tcid, eid, ComponentKind::Text, &mut lamport);
                        set_prop(
                            &mut store,
                            tcid,
                            edit_field_id::UI_TEXT_CONTENT,
                            PropValue::Bytes(label.text.as_str().as_bytes().to_vec()),
                            &mut lamport,
                        );
                        set_prop(
                            &mut store,
                            tcid,
                            edit_field_id::UI_TEXT_COLOR,
                            PropValue::F32x4(rgba),
                            &mut lamport,
                        );
                        let px = (label.scale * 13.0).clamp(8.0, 64.0);
                        set_prop(
                            &mut store,
                            tcid,
                            edit_field_id::UI_TEXT_SIZE,
                            PropValue::F32(px),
                            &mut lamport,
                        );
                    }
                }
                _ => {}
            }
            visual_nodes += 1;
        }

        // 2. Emit interactive widget nodes (`ModalOverlay` / `TextField` / `Button`).
        // Widgets registered after a full-canvas modal backdrop become children of that
        // `ModalOverlay` entity so `UixEngine`'s Pass 2 renders and hit-tests modal content
        // directly above the ray-blocking `ModalBackdrop`.
        let mut modal_parent: Option<EntityId> = None;
        for hit in layer.hits.iter().take(hit_budget) {
            let [x, y, w, h] = hit.rect;
            if !x.is_finite() || !y.is_finite() || w <= 0.0 || h <= 0.0 {
                continue;
            }
            let eid = next_eid;
            next_eid = next_eid.saturating_add(1);

            if is_full_canvas_modal_backdrop(hit.widget) {
                spawn_node(&mut store, eid, Some(CANVAS_ENTITY_ID), &mut lamport);
                attach_rect(
                    &mut store,
                    eid,
                    [0.0, 0.0, res_x, res_y],
                    &mut next_cid,
                    &mut lamport,
                );
                let mcid = alloc_cid(&mut next_cid);
                attach_comp(
                    &mut store,
                    mcid,
                    eid,
                    ComponentKind::ModalOverlay,
                    &mut lamport,
                );
                set_prop(
                    &mut store,
                    mcid,
                    edit_field_id::MODAL_OVERLAY_ACTIVE,
                    PropValue::Bool(true),
                    &mut lamport,
                );
                set_prop(
                    &mut store,
                    mcid,
                    edit_field_id::MODAL_OVERLAY_DIM_COLOR,
                    PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
                    &mut lamport,
                );
                set_prop(
                    &mut store,
                    mcid,
                    edit_field_id::MODAL_OVERLAY_CLOSE_ON_BACKDROP,
                    PropValue::Bool(matches!(
                        hit.widget,
                        WidgetId::GatewayPrefsBackdrop
                            | WidgetId::MicModeMenuDismiss
                            | WidgetId::FederationVisitBlocker
                    )),
                    &mut lamport,
                );
                widget_map.insert(mcid, hit.widget);
                modal_parent = Some(eid);
            } else if let Some(tf) = text_field_binding(state, hit.widget) {
                let parent = modal_parent.unwrap_or(CANVAS_ENTITY_ID);
                spawn_node(&mut store, eid, Some(parent), &mut lamport);
                attach_rect(&mut store, eid, [x, y, w, h], &mut next_cid, &mut lamport);
                let tf_cid = alloc_cid(&mut next_cid);
                attach_comp(
                    &mut store,
                    tf_cid,
                    eid,
                    ComponentKind::TextField,
                    &mut lamport,
                );
                set_prop(
                    &mut store,
                    tf_cid,
                    edit_field_id::TEXT_FIELD_TEXT,
                    PropValue::Bytes(tf.text.as_bytes().to_vec()),
                    &mut lamport,
                );
                set_prop(
                    &mut store,
                    tf_cid,
                    edit_field_id::TEXT_FIELD_PLACEHOLDER,
                    PropValue::Bytes(tf.placeholder.as_bytes().to_vec()),
                    &mut lamport,
                );
                if tf.is_password {
                    set_prop(
                        &mut store,
                        tf_cid,
                        edit_field_id::TEXT_FIELD_IS_PASSWORD,
                        PropValue::Bool(true),
                        &mut lamport,
                    );
                }
                widget_map.insert(tf_cid, hit.widget);
                if tf.is_focused {
                    focused_tf = Some((eid, tf_cid, tf.is_password));
                }
            } else {
                let parent = modal_parent.unwrap_or(CANVAS_ENTITY_ID);
                spawn_node(&mut store, eid, Some(parent), &mut lamport);
                attach_rect(&mut store, eid, [x, y, w, h], &mut next_cid, &mut lamport);
                let bcid = alloc_cid(&mut next_cid);
                attach_comp(&mut store, bcid, eid, ComponentKind::Button, &mut lamport);
                widget_map.insert(bcid, hit.widget);
            }
        }

        // Synchronize volatile focus state for active TextField (secret fields never attach IME).
        self.volatile = WorldUiVolatileState::new();
        if let Some((eid, tf_cid, is_password)) = focused_tf {
            self.volatile
                .focus_text_field(&store, CANVAS_ENTITY_ID, eid, tf_cid);
            if !is_password && !state.connection.ime_preedit_paint.is_empty() {
                let _ = self
                    .volatile
                    .text_field_mut()
                    .set_ime_preedit(&state.connection.ime_preedit_paint);
            }
        }

        self.scene = store;
        self.widget_map = widget_map;
        self.active = true;

        let boards_begun = tier2.is_some();
        self.engine.sync_with_volatile(
            &self.scene,
            UixPoseSource::Fixed(Mat4::IDENTITY),
            None,
            WorldUiHoverState::default(),
            &self.volatile,
            boards_begun,
            tier2,
        );
    }

    pub(super) fn hit_test_with_rect(&self, px: f32, py: f32) -> Option<(WidgetId, [f32; 4])> {
        if !self.active || !px.is_finite() || !py.is_finite() {
            return None;
        }
        let canvas = self.engine.canvases().first()?;
        let modal_floor = canvas
            .widgets
            .iter()
            .rposition(|w| matches!(w.kind, WorldUiWidgetKind::ModalBackdrop { .. }))
            .unwrap_or(0);
        let mut matched: Option<(WidgetId, [f32; 4])> = None;
        for w in &canvas.widgets[modal_floor..] {
            if !w.clip.contains(px, py) || !w.rect.contains(px, py) {
                continue;
            }
            if let Some(&wid) = self.widget_map.get(&w.component_id) {
                matched = Some((wid, [w.rect.x, w.rect.y, w.rect.w, w.rect.h]));
            }
        }
        matched
    }

    pub(super) fn widget_rect(&self, target: WidgetId) -> Option<[f32; 4]> {
        if !self.active {
            return None;
        }
        let canvas = self.engine.canvases().first()?;
        canvas.widgets.iter().rev().find_map(|w| {
            if self.widget_map.get(&w.component_id).copied() == Some(target) {
                Some([w.rect.x, w.rect.y, w.rect.w, w.rect.h])
            } else {
                None
            }
        })
    }
}
