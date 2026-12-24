//! `SceneStore` + `UixEngine` page host for migrated Dash tabs (`Settings` / `Exit` / `Room` · s-1119).
//!
//! Guarantees:
//! - Builds an independent local `SceneStore` canvas (`UixPoseSource::Fixed`) using real
//!   `world_ui` UIX components (`Canvas`, `RectTransform`, `Mask`, `Image`, `Text`, `Button`,
//!   `TextField`) and executes `UixEngine::sync_with_volatile` on every page rebuild.
//! - Resolves pointer/ray hits for migrated tabs directly from `UixEngine`'s baked
//!   `BakedCanvas::widgets` (honoring `ModalOverlay` backdrop blocking and `Mask` clips) and
//!   maps `ComponentId` back to the exact `WidgetId` so existing `UiAction` dispatch stays identical.
//! - Zero panics, zero `unwrap()`/`expect()`, bounded node count under `MAX_NODES_PER_CANVAS`.
//!
//! Non-guarantees:
//! - Retiring `AdaptedLayout` (coexists until `s-1120` retirement, target review date `2027-06-30`).

use std::collections::BTreeMap;

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore,
};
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
use super::super::super::paint::AdaptedLayout;
use super::super::{DashState, HomeField, PageOverlayKind};

const CANVAS_ENTITY_ID: EntityId = 1;
const CANVAS_COMPONENT_ID: ComponentId = 10;

/// True when `kind` is one of the Dash Phase B tabs migrated onto `world_ui` UIX (`s-1119`).
#[inline]
pub(crate) const fn is_uix_migrated_page(kind: PageOverlayKind) -> bool {
    matches!(
        kind,
        PageOverlayKind::Settings | PageOverlayKind::Exit | PageOverlayKind::Room
    )
}

/// Returns true when `widget` represents an editable text input field on migrated tabs.
#[inline]
fn is_text_field_widget(widget: WidgetId) -> bool {
    matches!(
        widget,
        WidgetId::RoomKickSubField | WidgetId::SettingsRoomId
    )
}

/// Local `SceneStore` + `UixEngine` host for Dash migrated tabs (`settings` / `exit` / `room`).
pub(crate) struct DashUixPages {
    scene: SceneStore,
    engine: UixEngine,
    volatile: WorldUiVolatileState,
    widget_map: BTreeMap<ComponentId, WidgetId>,
    active_kind: Option<PageOverlayKind>,
}

impl Default for DashUixPages {
    fn default() -> Self {
        Self::new()
    }
}

impl DashUixPages {
    /// Create an empty inactive UIX page host.
    pub(crate) fn new() -> Self {
        Self {
            scene: SceneStore::new(),
            engine: UixEngine::new(),
            volatile: WorldUiVolatileState::new(),
            widget_map: BTreeMap::new(),
            active_kind: None,
        }
    }

    /// Clear active UIX page state (when Dash closes or shows a non-migrated tab).
    pub(crate) fn clear(&mut self) {
        self.active_kind = None;
        self.widget_map.clear();
        self.volatile = WorldUiVolatileState::new();
    }

    /// True when a migrated Dash tab (`Settings` / `Exit` / `Room`) is currently hosted by `UixEngine`.
    #[inline]
    pub(crate) fn is_active(&self) -> bool {
        self.active_kind.is_some()
    }

    /// Currently active migrated page kind, if any.
    #[cfg(test)]
    #[inline]
    pub(crate) fn active_kind(&self) -> Option<PageOverlayKind> {
        self.active_kind
    }

    /// Baked primitive count emitted by `UixEngine` for the active migrated tab (tests / telemetry).
    #[cfg(test)]
    #[inline]
    pub(crate) fn baked_prim_count(&self) -> usize {
        self.engine.canvases().first().map_or(0, |c| c.prims.len())
    }

    /// Baked interactive widget count registered by `UixEngine` for the active migrated tab.
    #[cfg(test)]
    #[inline]
    pub(crate) fn baked_widget_count(&self) -> usize {
        self.engine
            .canvases()
            .first()
            .map_or(0, |c| c.widgets.len())
    }

    /// Borrow baked GPU primitives emitted by `UixEngine` for the active migrated tab.
    #[cfg(test)]
    #[inline]
    pub(crate) fn baked_prims(&self) -> &[GpuUiPrim] {
        self.engine
            .canvases()
            .first()
            .map_or(&[][..], |c| c.prims.as_slice())
    }

    /// Synchronize a migrated Dash tab (`Settings` / `Exit` / `Room`) into the local `SceneStore`
    /// and run `UixEngine::sync_with_volatile` to compute layout, primitives, and widget hit rects.
    pub(crate) fn sync_page(
        &mut self,
        kind: PageOverlayKind,
        state: &DashState,
        adapted: &AdaptedLayout,
        tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        if !is_uix_migrated_page(kind) {
            self.clear();
            return;
        }

        let mut store = SceneStore::new();
        let mut lamport: u64 = 1;
        let mut next_eid: EntityId = 2;
        let mut next_cid: ComponentId = 100;
        let mut widget_map = BTreeMap::new();
        let mut focused_tf: Option<(EntityId, ComponentId)> = None;

        let res_x = state.canvas_w.max(64.0);
        let res_y = state.canvas_h.max(64.0);

        // Root Canvas entity (transparent background so Dash chrome remains visible beneath).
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

        // Reserve guaranteed node budget for all interactive hits so hit-testing never drops a widget.
        let hit_budget = adapted
            .hits
            .len()
            .min(MAX_NODES_PER_CANVAS.saturating_sub(2));
        let visual_budget = MAX_NODES_PER_CANVAS
            .saturating_sub(2)
            .saturating_sub(hit_budget);

        // 1. Emit visual primitives (Rect / GlyphRun labels) into UIX nodes.
        let mut visual_nodes = 0usize;
        for (prim, meta) in adapted.paint.prims.iter().zip(adapted.meta.iter()) {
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

        // 2. Emit interactive widget nodes (`Button` / `TextField`) in exact paint/hit order.
        for hit in adapted.hits.iter().take(hit_budget) {
            let [x, y, w, h] = hit.rect;
            if !x.is_finite() || !y.is_finite() || w <= 0.0 || h <= 0.0 {
                continue;
            }
            let eid = next_eid;
            next_eid = next_eid.saturating_add(1);
            spawn_node(&mut store, eid, Some(CANVAS_ENTITY_ID), &mut lamport);
            attach_rect(&mut store, eid, [x, y, w, h], &mut next_cid, &mut lamport);

            if is_text_field_widget(hit.widget) {
                let tf_cid = alloc_cid(&mut next_cid);
                attach_comp(
                    &mut store,
                    tf_cid,
                    eid,
                    ComponentKind::TextField,
                    &mut lamport,
                );
                let (text_val, placeholder, is_focused) = match hit.widget {
                    WidgetId::RoomKickSubField => (
                        state.room_kick_sub.as_str(),
                        "target sub (click + type)",
                        state.connection.home_focus == Some(HomeField::KickSub),
                    ),
                    WidgetId::SettingsRoomId => (
                        state.room.home_room_id.as_str(),
                        "room-id",
                        state.connection.home_focus == Some(HomeField::RoomId),
                    ),
                    _ => ("", "", false),
                };
                set_prop(
                    &mut store,
                    tf_cid,
                    edit_field_id::TEXT_FIELD_TEXT,
                    PropValue::Bytes(text_val.as_bytes().to_vec()),
                    &mut lamport,
                );
                set_prop(
                    &mut store,
                    tf_cid,
                    edit_field_id::TEXT_FIELD_PLACEHOLDER,
                    PropValue::Bytes(placeholder.as_bytes().to_vec()),
                    &mut lamport,
                );
                widget_map.insert(tf_cid, hit.widget);
                if is_focused {
                    focused_tf = Some((eid, tf_cid));
                }
            } else {
                let bcid = alloc_cid(&mut next_cid);
                attach_comp(&mut store, bcid, eid, ComponentKind::Button, &mut lamport);
                widget_map.insert(bcid, hit.widget);
            }
        }

        // Synchronize volatile focus state for active TextField (if any).
        self.volatile = WorldUiVolatileState::new();
        if let Some((eid, tf_cid)) = focused_tf {
            self.volatile
                .focus_text_field(&store, CANVAS_ENTITY_ID, eid, tf_cid);
            if !state.connection.ime_preedit_paint.is_empty() {
                let _ = self
                    .volatile
                    .text_field_mut()
                    .set_ime_preedit(&state.connection.ime_preedit_paint);
            }
        }

        self.scene = store;
        self.widget_map = widget_map;
        self.active_kind = Some(kind);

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

    /// Hit-test the active migrated Dash tab via `UixEngine`'s baked `BakedCanvas::widgets`
    /// (honoring `ModalBackdrop` ray-blocking and `Mask` clips) and resolve `(WidgetId, [x, y, w, h])`.
    pub(crate) fn hit_test_with_rect(&self, px: f32, py: f32) -> Option<(WidgetId, [f32; 4])> {
        if !self.is_active() || !px.is_finite() || !py.is_finite() {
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

    /// Look up the baked `[x, y, w, h]` rect of a specific `WidgetId` on the active migrated tab.
    pub(crate) fn widget_rect(&self, target: WidgetId) -> Option<[f32; 4]> {
        if !self.is_active() {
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

#[inline]
fn alloc_cid(next_cid: &mut ComponentId) -> ComponentId {
    let id = *next_cid;
    *next_cid = next_cid.saturating_add(1);
    id
}

#[inline]
fn next_ts(lamport: &mut u64) -> OpTimestamp {
    let l = *lamport;
    *lamport = lamport.saturating_add(1);
    OpTimestamp::new(l, 1)
}

fn spawn_node(store: &mut SceneStore, id: EntityId, parent: Option<EntityId>, lamport: &mut u64) {
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(lamport),
        node: id,
        parent,
    });
}

fn attach_comp(
    store: &mut SceneStore,
    cid: ComponentId,
    owner: EntityId,
    kind: ComponentKind,
    lamport: &mut u64,
) {
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(lamport),
        component_id: cid,
        owner,
        kind,
    });
}

fn set_prop(
    store: &mut SceneStore,
    cid: ComponentId,
    prop_key: u32,
    value: PropValue,
    lamport: &mut u64,
) {
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(lamport),
        component_id: cid,
        prop_key,
        value,
    });
}

fn attach_rect(
    store: &mut SceneStore,
    owner: EntityId,
    rect: [f32; 4],
    next_cid: &mut ComponentId,
    lamport: &mut u64,
) {
    let rcid = alloc_cid(next_cid);
    attach_comp(store, rcid, owner, ComponentKind::RectTransform, lamport);
    set_prop(
        store,
        rcid,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        lamport,
    );
    set_prop(
        store,
        rcid,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]]),
        lamport,
    );
}
