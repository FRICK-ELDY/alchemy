//! Spatial Lens — Resonite-like spatial inspector without UIX-as-slots (x00ba–x00bd / x00ed / x00f2–x00f4).
//!
//! Guarantees: 1 panel = 1 board; GpuUiPrim packing; instanced 1 prim = 1 quad draw (x00f8 S1);
//! per panel **color then depth shell**; **view-space Z back-to-front** among panels;
//! Hierarchy/Inspector extract from a per-frame [`FrameViewPair`] (`Arc<SceneStore>` + display
//! snapshot); **Hierarchy name / EntityId substring filter** (S28); panel OBB→UV hit + Stickiness;
//! G0 glass via ui-core Theme (x00ec / x00f7); Tier-1 font atlases via ui-text (x00ed → x00f9);
//! Inspector POS scrub → signed `EditSetField` Commit (x00f2); signed edit ACL via
//! `inspector_edit` + [`PendingEditOverlay`] rollback on reject; Dual-AST Ring 2 volatile preview
//! hooks for light/material intensity without mutating Ring 1 `scene_rev` (S24); SoftLease chrome
//! (`LK` + holder · x00f3); multi-axis draft + 1 proposal (x00f4); AdaptedLayout view path
//! (x0103 F5.1); distance LOD1 bake (x0104 F5.2).
//! Non-guarantees: WorldRoot CRDT sync; Tear-Off; full CSS Flexbox wrapping (`world_ui` Phase 1
//! supports 1-pass stack + anchor `Canvas` boards only);
//! peer-issued `CreateNode` / remote `EntityId` allocation in the Lens chrome;
//! background blur (G1); Context / KB / candidates still CPU-pack every draw (Dash clean-frame
//! pack skip is in `system_ui::dash_panel` via `DashPackKey`, issue #316; Tier2 Dash/boards
//! atlases are separate); sharing FontSystem across those atlases (future);
//! FS Early-Z savings between translucent panels (BTF α 合成が優先; depth shell は最終深度封じ用);
//! Grab release Commit.

#![forbid(unsafe_code)]

pub mod binding;
pub mod brand;
pub mod controller;
pub mod extract;
pub mod formula_text;
pub mod frame_view;
pub mod glass;
pub mod gpu;
pub mod hit;
pub mod inspector_edit;
pub mod laser;
pub mod lod;
pub mod msdf;
pub mod prim;
pub mod property_schema;
pub mod shader_text;
pub mod shaders;
pub mod shared_slot;

pub use controller::{
    SpatialLensCommand, SpatialLensController, SpatialLensPointerInput, XrTextApplyKind,
    XrTextApplyPayload, XrTextApplyPublishResult,
};
#[cfg(test)]
pub use extract::GrabbedRefPayload;
pub use extract::{InspectorAction, SpatialLensState};
pub use frame_view::FrameViewPair;
pub use glass::GlassColor;
pub use gpu::{SpatialLensGpu, SurfaceCacheKey, Tier2GpuSlot};
pub use hit::{canvas_uv_to_world_pos, ray_dash_canvas_uv};
pub use laser::{
    HandLaserState, InteractionLaserConfig, LaserCursorKind, LaserFloatParam, QuadraticBezier3,
};
pub use prim::{GpuPanelHeader, GpuUiPrim};
