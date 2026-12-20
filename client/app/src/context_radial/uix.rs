//! Local non-network UIX controller for Context Radial (`SceneStore` + `UixEngine` · s-870).
//!
//! Guarantees:
//! - Runs on an isolated in-memory `SceneStore` with zero network traffic (0 bytes sent; works
//!   before login and while disconnected).
//! - Renders the radial menu via the shared [`UixEngine`] using `Canvas` → `ArcLayout` →
//!   per-item `OutlinedArc` + `Button` + `Text`, plus ring backdrop, circular center hub,
//!   status bar, and crosshair overlay (1 Canvas = 1 `GpuPanelHeader` = 1 DrawCall, always `LOD0`).
//! - Separates structural rebuilds (canvas size / item list changes) from incremental property
//!   updates (status text, crosshair position) and O(1) hover/press color patches (zero layout
//!   rebuilds on hover-only updates).
//! - Aligns `ArcLayout` sector angles (`start_angle_deg = 90 - 180 / N`, `clockwise = true`)
//!   with [`super::ContextRadialState`] polar hit-testing so drawn wedges and hit zones match.
//!
//! Non-guarantees:
//! - Network synchronization, submenu hierarchies, or `Dash` (`system_ui`) UIX migration.

use alchemy_protocol::edit_field_id as fid;
use alchemy_shared_sim::{
    ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore,
};
use alchemy_ui_text::Tier2Atlas;
use glam::Mat4;

use crate::spatial_lens::prim::{GpuPanelHeader, GpuUiPrim};
use crate::spatial_lens::Tier2GpuSlot;
use crate::world_ui::{UixEngine, UixPoseSource, WorldUiHoverState};

use super::state::{
    context_board_size, ContextItem, ContextItemId, ContextRadialState, INNER_RATIO, OUTER_RATIO,
    RING_DIAMETER,
};

const EID_CANVAS: EntityId = 1;
const EID_BACKDROP: EntityId = 2;
const EID_RING: EntityId = 3;
const EID_ITEM_BASE: EntityId = 100;
const EID_HUB: EntityId = 200;
const EID_STATUS: EntityId = 210;
const EID_CROSSHAIR_BASE: EntityId = 300;

const CID_CANVAS: ComponentId = 100;
const CID_BACKDROP_RECT: ComponentId = 200;
const CID_BACKDROP_ARC: ComponentId = 201;
const CID_RING_RECT: ComponentId = 300;
const CID_RING_ARC_LAYOUT: ComponentId = 301;
const CID_ITEM_BASE: ComponentId = 1000;
const CID_HUB_RECT: ComponentId = 2000;
const CID_HUB_IMAGE: ComponentId = 2001;
const CID_STATUS_RECT: ComponentId = 2100;
const CID_STATUS_TEXT: ComponentId = 2101;
const CID_CROSSHAIR_BASE: ComponentId = 3000;

pub(super) const RING_RADIUS: f32 = RING_DIAMETER * 0.5;
pub(super) const SECTOR_SEPARATION_DEG: f32 = 4.0;
/// Upper bound on rendered radial sectors so item IDs never collide with hub/status/crosshair
/// (`EID_HUB = 200`, `CID_HUB_RECT = 2000`) and `slot_arc` stays strictly above separation.
pub(super) const MAX_RADIAL_ITEMS: usize = 32;
const FALLBACK_CANVAS_W: f32 = 960.0;
const FALLBACK_CANVAS_H: f32 = 540.0;

pub(super) const COLOR_TRANSPARENT: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
pub(super) const COLOR_BACKDROP_FILL: [f32; 4] = [0.06, 0.08, 0.12, 0.78];
pub(super) const COLOR_BACKDROP_BORDER: [f32; 4] = [0.22, 0.30, 0.42, 0.65];
pub(super) const COLOR_ITEM_FILL: [f32; 4] = [0.16, 0.28, 0.44, 0.94];
pub(super) const COLOR_ITEM_BORDER: [f32; 4] = [0.45, 0.68, 0.92, 0.95];
pub(super) const COLOR_ITEM_HOVER: [f32; 4] = [0.25, 0.56, 0.86, 0.98];
pub(super) const COLOR_ITEM_PRESS: [f32; 4] = [0.18, 0.44, 0.74, 0.98];
pub(super) const COLOR_ITEM_DISABLED_FILL: [f32; 4] = [0.20, 0.21, 0.25, 0.88];
pub(super) const COLOR_ITEM_DISABLED_BORDER: [f32; 4] = [0.32, 0.34, 0.40, 0.75];
pub(super) const COLOR_LABEL_ENABLED: [f32; 4] = [0.96, 0.97, 0.99, 1.0];
pub(super) const COLOR_LABEL_DISABLED: [f32; 4] = [0.62, 0.64, 0.70, 0.90];
pub(super) const COLOR_HUB_FILL: [f32; 4] = [0.14, 0.17, 0.24, 0.95];
pub(super) const COLOR_HUB_BORDER: [f32; 4] = [0.42, 0.56, 0.76, 0.92];
pub(super) const COLOR_STATUS_TEXT: [f32; 4] = [0.94, 0.88, 0.62, 1.0];
const COLOR_CROSSHAIR_WHITE: [f32; 4] = [1.0, 1.0, 1.0, 0.95];
const COLOR_CROSSHAIR_TIP: [f32; 4] = [89.0 / 255.0, 217.0 / 255.0, 1.0, 1.0];

const CROSSHAIR_ARM: f32 = 10.0;
const CROSSHAIR_THICK: f32 = 3.0;
const CROSSHAIR_TIP: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ItemSig {
    pub(super) id: ContextItemId,
    pub(super) label: &'static str,
    pub(super) enabled: bool,
}

/// Local non-network UIX renderer for [`ContextRadialState`].
pub struct ContextRadialUix {
    store: SceneStore,
    engine: UixEngine,
    lamport: u64,
    built: bool,
    built_canvas_size: (f32, f32),
    built_items: Vec<ItemSig>,
    built_status: String,
    built_pointer: Option<(f32, f32)>,
    item_button_cids: Vec<Option<ComponentId>>,
}

impl Default for ContextRadialUix {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextRadialUix {
    /// Create a new local Context Radial UIX controller with an empty in-memory `SceneStore`.
    pub fn new() -> Self {
        Self {
            store: SceneStore::new(),
            engine: UixEngine::new(),
            lamport: 0,
            built: false,
            built_canvas_size: (0.0, 0.0),
            built_items: Vec::with_capacity(8),
            built_status: String::new(),
            built_pointer: None,
            item_button_cids: Vec::with_capacity(8),
        }
    }

    /// Synchronize the local `SceneStore` + `UixEngine` from `state` and append the baked
    /// `GpuPanelHeader` + `GpuUiPrim` slices into the shared `SpatialLensGpu` upload buffers.
    pub fn sync_and_append(
        &mut self,
        state: &ContextRadialState,
        world_matrix: Mat4,
        boards_tier2_begun: bool,
        tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
        out_headers: &mut Vec<GpuPanelHeader>,
        out_prims: &mut Vec<GpuUiPrim>,
    ) {
        self.sync(state, world_matrix, boards_tier2_begun, tier2);
        self.engine.append_to_upload(out_headers, out_prims);
    }

    /// Synchronize the local `SceneStore` and `UixEngine` with `state` (0 network bytes).
    pub fn sync(
        &mut self,
        state: &ContextRadialState,
        world_matrix: Mat4,
        boards_tier2_begun: bool,
        tier2: Option<(&mut Tier2Atlas, Tier2GpuSlot)>,
    ) {
        let canvas_size = sanitize_canvas_size(state.canvas_w, state.canvas_h);
        let items = &state.items[..state.items.len().min(MAX_RADIAL_ITEMS)];
        let pointer = state
            .pointer
            .filter(|(x, y)| x.is_finite() && y.is_finite());

        if !self.built
            || self.built_canvas_size != canvas_size
            || !items_match(&self.built_items, items)
        {
            self.rebuild_store(canvas_size, items, &state.status, pointer);
        } else {
            if self.built_status != state.status {
                self.set_bytes(
                    CID_STATUS_TEXT,
                    fid::UI_TEXT_CONTENT,
                    state.status.as_bytes(),
                );
                self.built_status.clear();
                self.built_status.push_str(&state.status);
            }
            if self.built_pointer != pointer {
                self.apply_pointer(pointer);
                self.built_pointer = pointer;
            }
        }

        let hovered_widget = state
            .hover
            .and_then(|idx| self.item_button_cids.get(idx).copied().flatten());
        let pressed_widget = state.primary_down.then_some(hovered_widget).flatten();
        let hover = WorldUiHoverState {
            hovered_widget,
            pressed_widget,
        };

        // `camera_eye = None` forces LOD0 so the near-field radial menu never degrades to a glass plate.
        self.engine.sync(
            &self.store,
            UixPoseSource::Fixed(world_matrix),
            None,
            hover,
            boards_tier2_begun,
            tier2,
        );
    }

    #[cfg(test)]
    pub(crate) fn engine(&self) -> &UixEngine {
        &self.engine
    }

    fn next_ts(&mut self) -> OpTimestamp {
        self.lamport = self.lamport.saturating_add(1);
        OpTimestamp::new(self.lamport, 1)
    }

    fn spawn(&mut self, node: EntityId, parent: Option<EntityId>) {
        let ts = self.next_ts();
        let _ = self
            .store
            .apply_sparse(CrdtOp::SpawnNode { ts, node, parent });
    }

    fn attach(&mut self, component_id: ComponentId, owner: EntityId, kind: ComponentKind) {
        let ts = self.next_ts();
        let _ = self.store.apply_sparse(CrdtOp::AttachComponent {
            ts,
            component_id,
            owner,
            kind,
        });
    }

    fn set_prop(&mut self, component_id: ComponentId, prop_key: u32, value: PropValue) {
        let ts = self.next_ts();
        let _ = self.store.apply_sparse(CrdtOp::SetComponentProperty {
            ts,
            component_id,
            prop_key,
            value,
        });
    }

    fn set_f32(&mut self, cid: ComponentId, key: u32, v: f32) {
        self.set_prop(cid, key, PropValue::F32(v));
    }

    fn set_f32x4(&mut self, cid: ComponentId, key: u32, v: [f32; 4]) {
        self.set_prop(cid, key, PropValue::F32x4(v));
    }

    fn set_bool(&mut self, cid: ComponentId, key: u32, v: bool) {
        self.set_prop(cid, key, PropValue::Bool(v));
    }

    fn set_u32(&mut self, cid: ComponentId, key: u32, v: u32) {
        self.set_prop(cid, key, PropValue::U32(v));
    }

    fn set_bytes(&mut self, cid: ComponentId, key: u32, v: &[u8]) {
        self.set_prop(cid, key, PropValue::Bytes(v.to_vec()));
    }

    fn set_enabled(&mut self, component_id: ComponentId, enabled: bool) {
        let ts = self.next_ts();
        let _ = self.store.apply_sparse(CrdtOp::SetComponentEnabled {
            ts,
            component_id,
            enabled,
        });
    }

    fn attach_rect(
        &mut self,
        rect_cid: ComponentId,
        eid: EntityId,
        anchors: [f32; 4],
        offsets: [f32; 4],
    ) {
        self.attach(rect_cid, eid, ComponentKind::RectTransform);
        self.set_f32x4(rect_cid, fid::UI_RECT_ANCHORS, anchors);
        self.set_f32x4(rect_cid, fid::UI_RECT_OFFSETS, offsets);
    }

    fn rebuild_store(
        &mut self,
        canvas_size: (f32, f32),
        items: &[ContextItem],
        status: &str,
        pointer: Option<(f32, f32)>,
    ) {
        self.store = SceneStore::new();
        self.item_button_cids.clear();

        let (cw, ch) = canvas_size;
        let (bw, bh) = context_board_size(cw, ch);

        // 1. Canvas root (transparent plate so only the radial ring floats in 3D space).
        self.spawn(EID_CANVAS, None);
        self.attach(CID_CANVAS, EID_CANVAS, ComponentKind::Canvas);
        self.set_f32(CID_CANVAS, fid::UI_CANVAS_WIDTH_M, bw);
        self.set_f32(CID_CANVAS, fid::UI_CANVAS_HEIGHT_M, bh);
        self.set_f32(CID_CANVAS, fid::UI_CANVAS_RES_X, cw);
        self.set_f32(CID_CANVAS, fid::UI_CANVAS_RES_Y, ch);
        self.set_f32x4(CID_CANVAS, fid::UI_CANVAS_BG_COLOR, COLOR_TRANSPARENT);
        self.set_bool(CID_CANVAS, fid::UI_CANVAS_INTERACTABLE, true);

        // 2. Annular backdrop behind sector wedges.
        let ring_offsets = [-RING_RADIUS, -RING_RADIUS, RING_RADIUS, RING_RADIUS];
        self.spawn(EID_BACKDROP, Some(EID_CANVAS));
        self.attach_rect(CID_BACKDROP_RECT, EID_BACKDROP, [0.5; 4], ring_offsets);
        let c = CID_BACKDROP_ARC;
        self.attach(c, EID_BACKDROP, ComponentKind::OutlinedArc);
        self.set_f32(c, fid::OUTLINED_ARC_START_ANGLE, 0.0);
        self.set_f32(c, fid::OUTLINED_ARC_SWEEP_ANGLE, 360.0);
        self.set_f32(c, fid::OUTLINED_ARC_INNER_RADIUS, INNER_RATIO);
        self.set_f32(c, fid::OUTLINED_ARC_OUTER_RADIUS, OUTER_RATIO);
        self.set_f32x4(c, fid::OUTLINED_ARC_FILL_COLOR, COLOR_BACKDROP_FILL);
        self.set_f32x4(c, fid::OUTLINED_ARC_BORDER_COLOR, COLOR_BACKDROP_BORDER);
        self.set_f32(c, fid::OUTLINED_ARC_BORDER_WIDTH, 1.5);

        // 3. ArcLayout container + sector children (OutlinedArc + Button + Text).
        let n = items.len();
        let slot_arc = if n > 0 { 360.0 / (n as f32) } else { 360.0 };
        let start_angle_deg = 90.0 - 0.5 * slot_arc;
        let separation_deg = if n <= 1 { 0.0 } else { SECTOR_SEPARATION_DEG };

        self.spawn(EID_RING, Some(EID_CANVAS));
        self.attach_rect(CID_RING_RECT, EID_RING, [0.5; 4], ring_offsets);
        let c = CID_RING_ARC_LAYOUT;
        self.attach(c, EID_RING, ComponentKind::ArcLayout);
        self.set_f32(c, fid::ARC_LAYOUT_START_ANGLE, start_angle_deg);
        self.set_f32(c, fid::ARC_LAYOUT_TOTAL_ARC, 360.0);
        self.set_f32(c, fid::ARC_LAYOUT_SEPARATION, separation_deg);
        self.set_f32(c, fid::ARC_LAYOUT_INNER_RADIUS, INNER_RATIO);
        self.set_f32(c, fid::ARC_LAYOUT_OUTER_RADIUS, OUTER_RATIO);
        self.set_bool(c, fid::ARC_LAYOUT_CLOCKWISE, true);
        self.set_f32(c, fid::ARC_LAYOUT_LABEL_RADIUS, 0.0);

        for (i, item) in items.iter().enumerate() {
            let eid = EID_ITEM_BASE + (i as u32);
            let base_cid = CID_ITEM_BASE + (i as u64) * 10;
            let (arc_cid, btn_cid, txt_cid) = (base_cid, base_cid + 1, base_cid + 2);
            let (fill, border, label_color) = if item.enabled {
                (COLOR_ITEM_FILL, COLOR_ITEM_BORDER, COLOR_LABEL_ENABLED)
            } else {
                (
                    COLOR_ITEM_DISABLED_FILL,
                    COLOR_ITEM_DISABLED_BORDER,
                    COLOR_LABEL_DISABLED,
                )
            };

            self.spawn(eid, Some(EID_RING));
            self.attach(arc_cid, eid, ComponentKind::OutlinedArc);
            self.set_f32x4(arc_cid, fid::OUTLINED_ARC_FILL_COLOR, fill);
            self.set_f32x4(arc_cid, fid::OUTLINED_ARC_BORDER_COLOR, border);
            self.set_f32(arc_cid, fid::OUTLINED_ARC_BORDER_WIDTH, 1.5);

            if item.enabled {
                self.attach(btn_cid, eid, ComponentKind::Button);
                self.set_f32x4(btn_cid, fid::UI_BUTTON_HOVER_COLOR, COLOR_ITEM_HOVER);
                self.set_f32x4(btn_cid, fid::UI_BUTTON_PRESS_COLOR, COLOR_ITEM_PRESS);
                self.item_button_cids.push(Some(btn_cid));
            } else {
                self.item_button_cids.push(None);
            }

            self.attach(txt_cid, eid, ComponentKind::Text);
            self.set_bytes(txt_cid, fid::UI_TEXT_CONTENT, item.label.as_bytes());
            self.set_f32x4(txt_cid, fid::UI_TEXT_COLOR, label_color);
            self.set_f32(txt_cid, fid::UI_TEXT_SIZE, 16.0);
            self.set_u32(txt_cid, fid::UI_TEXT_ALIGN, 1);
        }

        // 4. Circular center hub.
        let hub_r = RING_RADIUS * INNER_RATIO;
        self.spawn(EID_HUB, Some(EID_CANVAS));
        self.attach_rect(
            CID_HUB_RECT,
            EID_HUB,
            [0.5, 0.5, 0.5, 0.5],
            [-hub_r, -hub_r, hub_r, hub_r],
        );
        self.attach(CID_HUB_IMAGE, EID_HUB, ComponentKind::Image);
        self.set_f32x4(CID_HUB_IMAGE, fid::UI_IMAGE_COLOR, COLOR_HUB_FILL);
        self.set_f32x4(CID_HUB_IMAGE, fid::UI_IMAGE_BORDER_COLOR, COLOR_HUB_BORDER);
        self.set_f32(CID_HUB_IMAGE, fid::UI_IMAGE_BORDER_WIDTH, 2.0);
        self.set_f32(CID_HUB_IMAGE, fid::UI_IMAGE_CORNER_RADIUS, hub_r);

        // 5. Status text banner along the bottom of the board.
        self.spawn(EID_STATUS, Some(EID_CANVAS));
        self.attach_rect(
            CID_STATUS_RECT,
            EID_STATUS,
            [0.0, 1.0, 1.0, 1.0],
            [24.0, -48.0, -24.0, -16.0],
        );
        self.attach(CID_STATUS_TEXT, EID_STATUS, ComponentKind::Text);
        self.set_bytes(CID_STATUS_TEXT, fid::UI_TEXT_CONTENT, status.as_bytes());
        self.set_f32x4(CID_STATUS_TEXT, fid::UI_TEXT_COLOR, COLOR_STATUS_TEXT);
        self.set_f32(CID_STATUS_TEXT, fid::UI_TEXT_SIZE, 18.0);
        self.set_u32(CID_STATUS_TEXT, fid::UI_TEXT_ALIGN, 1);

        // 6. Top-most pointer crosshair (white arms + cyan tip) for look-capture / XR.
        for (i, color) in [
            COLOR_CROSSHAIR_WHITE,
            COLOR_CROSSHAIR_WHITE,
            COLOR_CROSSHAIR_TIP,
        ]
        .into_iter()
        .enumerate()
        {
            let eid = EID_CROSSHAIR_BASE + (i as u32);
            let rcid = CID_CROSSHAIR_BASE + (i as u64) * 10;
            self.spawn(eid, Some(EID_CANVAS));
            self.attach_rect(rcid, eid, [0.0; 4], [0.0; 4]);
            self.attach(rcid + 1, eid, ComponentKind::Image);
            self.set_f32x4(rcid + 1, fid::UI_IMAGE_COLOR, color);
            self.set_f32(rcid + 1, fid::UI_IMAGE_BORDER_WIDTH, 0.0);
            self.set_f32(rcid + 1, fid::UI_IMAGE_CORNER_RADIUS, 0.0);
        }
        self.apply_pointer(pointer);

        self.built = true;
        self.built_canvas_size = canvas_size;
        self.built_items.clear();
        self.built_items.extend(items.iter().map(|it| ItemSig {
            id: it.id,
            label: it.label,
            enabled: it.enabled,
        }));
        self.built_status.clear();
        self.built_status.push_str(status);
        self.built_pointer = pointer;
    }

    fn apply_pointer(&mut self, pointer: Option<(f32, f32)>) {
        if let Some((px, py)) = pointer {
            let (ht, hp) = (CROSSHAIR_THICK * 0.5, CROSSHAIR_TIP * 0.5);
            let rects = [
                [px - CROSSHAIR_ARM, py - ht, px + CROSSHAIR_ARM, py + ht],
                [px - ht, py - CROSSHAIR_ARM, px + ht, py + CROSSHAIR_ARM],
                [px - hp, py - hp, px + hp, py + hp],
            ];
            for (i, r) in rects.into_iter().enumerate() {
                let rcid = CID_CROSSHAIR_BASE + (i as u64) * 10;
                self.set_f32x4(rcid, fid::UI_RECT_OFFSETS, r);
                self.set_enabled(rcid + 1, true);
            }
        } else {
            for i in 0..3u64 {
                self.set_enabled(CID_CROSSHAIR_BASE + i * 10 + 1, false);
            }
        }
    }
}

pub(super) fn sanitize_canvas_size(w: f32, h: f32) -> (f32, f32) {
    let cw = if w.is_finite() && (64.0..=4096.0).contains(&w) {
        w
    } else {
        FALLBACK_CANVAS_W
    };
    let ch = if h.is_finite() && (64.0..=4096.0).contains(&h) {
        h
    } else {
        FALLBACK_CANVAS_H
    };
    (cw, ch)
}

pub(super) fn items_match(prev: &[ItemSig], next: &[ContextItem]) -> bool {
    prev.len() == next.len()
        && prev
            .iter()
            .zip(next.iter())
            .all(|(a, b)| a.id == b.id && a.label == b.label && a.enabled == b.enabled)
}
