//! Spatial Lens — Resonite-like spatial inspector without UIX-as-slots (x00ba–x00bd / x00ed / x00f2–x00f4).
//!
//! Guarantees: 1 panel = 1 board; GpuUiPrim packing; instanced 1 prim = 1 quad draw (x00f8 S1);
//! per panel **color then depth shell**; **view-space Z back-to-front** among panels;
//! Hierarchy/Inspector extract from Epoch; panel OBB→UV hit + Stickiness; G0 glass via ui-core
//! Theme (x00ec / x00f7); Tier-1 font atlases via ui-text (x00ed → x00f9); Inspector POS scrub →
//! SetField Commit (x00f2); SoftLease chrome (`LK` + holder · x00f3); multi-axis draft + 1 proposal
//! (x00f4); AdaptedLayout view path (x0103 F5.1); distance LOD1 bake (x0104 F5.2).
//! Non-guarantees: WorldRoot CRDT sync; Tear-Off; CJK atlas; CustomUIX flex; scene UI entities;
//! background blur (G1); CPU layout/paint skip on clean frames (→ F4 `view`);
//! FS Early-Z savings between translucent panels (BTF α 合成が優先; depth shell は最終深度封じ用);
//! Zenoh volatile scrub; Grab release Commit; XR Personal Lens wiring.

#![forbid(unsafe_code)]

pub mod extract;
pub mod glass;
pub mod gpu;
pub mod hit;
pub mod inspector_edit;
pub mod laser;
pub mod lod;
pub mod msdf;
pub mod prim;
pub mod shaders;

pub use extract::{
    decode_hierarchy_binding, decode_inspector_pos_binding, pack_personal_lens,
    place_in_front_of_eye, row_is_live, scrub_selected_row, SpatialLensState,
};
pub use glass::GlassColor;
pub use gpu::SpatialLensGpu;
pub use hit::{pick_panel, ray_dash_canvas_uv};
pub use laser::{HandLaserState, InteractionLaserConfig, LaserFloatParam};
pub use prim::{GpuPanelHeader, GpuUiPrim};
