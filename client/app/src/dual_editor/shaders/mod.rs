//! WGSL shader sources for the 3-draw-call `dual_editor` spatial node renderer (s-913).
//!
//! Guarantees:
//! - Three dedicated WGSL modules matching `GpuNodeCardInstance`, `GpuWireInstance`, and
//!   `GpuLabelGlyphInstance` (`#[repr(C, align(16))]`).
//! - All shaders are validated offline via `wgpu::naga` in unit tests.
//!
//! Non-guarantees:
//! - Runtime shader hot-reload.

#![forbid(unsafe_code)]

pub const VS_CARD: &str = "vs_card";
pub const FS_CARD: &str = "fs_card";
pub const VS_WIRE: &str = "vs_wire";
pub const FS_WIRE: &str = "fs_wire";
pub const VS_LABEL: &str = "vs_label";
pub const FS_LABEL: &str = "fs_label";

pub fn card_wgsl() -> &'static str {
    include_str!("node_card.wgsl")
}

pub fn wire_wgsl() -> &'static str {
    include_str!("bezier_wire.wgsl")
}

pub fn label_wgsl() -> &'static str {
    include_str!("msdf_label.wgsl")
}
