//! `#[repr(C)]` `Pod` GPU instance types and strict per-frame instance budgets for
//! the 3-draw-call spatial `FormulaNode` renderer (s-913).
//!
//! Guarantees:
//! - All GPU structs are `#[repr(C, align(16))]`, `bytemuck::Pod + Zeroable`, and match
//!   the WGSL storage buffer layouts byte-for-byte.
//! - Instance budgets scale deterministically from [`MAX_LOGIC_NODES_PER_TICK`].
//!
//! Non-guarantees:
//! - Dynamic unbounded node rendering beyond [`MAX_LOGIC_NODES_PER_TICK`].

#![forbid(unsafe_code)]

use alchemy_shared_sim::dual_ast::MAX_LOGIC_NODES_PER_TICK;
use alchemy_shared_sim::shader_ast::MAX_SHADER_NODES;
use bytemuck::{Pod, Zeroable};

/// Combined per-frame spatial node budget across Unpacked `FormulaRoot` and `ShaderRoot` graphs (s-1052).
pub const MAX_DUAL_EDITOR_NODES: usize = MAX_LOGIC_NODES_PER_TICK + MAX_SHADER_NODES;

/// Number of linear segments tessellated per cubic Bezier wire ribbon in the vertex shader.
pub const WIRE_SEGMENTS: u32 = 16;
/// Vertices emitted per wire instance (`WIRE_SEGMENTS * 6` = 2 triangles per quad segment).
pub const WIRE_VERTICES_PER_INSTANCE: u32 = WIRE_SEGMENTS * 6;

/// Maximum card + port dot + warning badge instances (1 card + up to 6 ports + 1 badge per node).
pub const MAX_NODE_CARD_INSTANCES: usize = MAX_DUAL_EDITOR_NODES * 8;
/// Maximum 3D Bezier wire ribbon instances (up to 4 data or 3 data + 1 impulse + 1 feedback per node).
pub const MAX_WIRE_INSTANCES: usize = MAX_DUAL_EDITOR_NODES * 5;
/// Maximum MSDF glyph instances (up to 48 ASCII glyphs per node).
pub const MAX_LABEL_GLYPH_INSTANCES: usize = MAX_DUAL_EDITOR_NODES * 48;

/// Instance kind constants stored in [`GpuNodeCardInstance::kind_flags`].
pub const CARD_KIND_BODY: u32 = 0;
pub const CARD_KIND_PORT_DOT: u32 = 1;
pub const CARD_KIND_WARNING_BADGE: u32 = 2;

/// Bit flags stored in [`GpuWireInstance::flags`].
pub const WIRE_FLAG_IMPULSE: u32 = 1 << 0;
pub const WIRE_FLAG_FEEDBACK: u32 = 1 << 1;
pub const WIRE_FLAG_WARNING: u32 = 1 << 2;

/// One 3D oriented card, port dot, or warning badge instance (64 bytes, 16-byte aligned).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuNodeCardInstance {
    /// `xyz` = world-space center (meters), `w` = corner radius (meters).
    pub world_pos_radius: [f32; 4],
    /// `xyz` = unit right axis in world space, `w` = full width (meters).
    pub right_width: [f32; 4],
    /// `xyz` = unit up axis in world space, `w` = full height (meters).
    pub up_height: [f32; 4],
    /// Fill color RGBA8 (little-endian).
    pub color_rgba: u32,
    /// Border color RGBA8 (little-endian).
    pub border_rgba: u32,
    /// `0 = NodeCard`, `1 = PortDot`, `2 = WarningBadge`.
    pub kind_flags: u32,
    /// Header strip RGBA8 for `NodeCard` (0 for dots/badges).
    pub header_rgba: u32,
}

/// One non-coplanar 3D cubic Bezier wire ribbon instance (80 bytes, 16-byte aligned).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuWireInstance {
    /// `xyz` = start port world position, `w` = ribbon half-width (meters).
    pub p0_width: [f32; 4],
    /// `xyz` = control point 1 world position, `w` = lane (`0.0` Dataflow, `1.0` Impulse/Feedback).
    pub p1_lane: [f32; 4],
    /// `xyz` = control point 2 world position, `w` = warning (`0.0` normal, `1.0` warning).
    pub p2_warn: [f32; 4],
    /// `xyz` = end port world position, `w` = reserved (`0.0`).
    pub p3_pad: [f32; 4],
    /// Primary wire color RGBA8.
    pub color_rgba: u32,
    /// Edge/dash accent color RGBA8.
    pub accent_rgba: u32,
    /// Segment count (always [`WIRE_SEGMENTS`]).
    pub segments: u32,
    /// Bitflags (`WIRE_FLAG_*`).
    pub flags: u32,
}

/// One 3D oriented MSDF glyph instance sharing the existing Tier-1 MSDF atlas (80 bytes, 16-byte aligned).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuLabelGlyphInstance {
    /// `xyz` = glyph quad center in world space, `w` = reserved (`0.0`).
    pub world_pos_pad: [f32; 4],
    /// `xyz` = unit right axis in world space, `w` = glyph quad width (meters).
    pub right_width: [f32; 4],
    /// `xyz` = unit up axis in world space, `w` = glyph quad height (meters).
    pub up_height: [f32; 4],
    /// `[u0, v0, u1, v1]` in the shared `alchemy_ui_text` Tier-1 MSDF atlas.
    pub uv_rect: [f32; 4],
    /// Glyph color RGBA8.
    pub color_rgba: u32,
    pub _pad0: u32,
    pub _pad1: u32,
    pub _pad2: u32,
}

/// Shared camera uniform for all 3 dual-editor instanced passes (80 bytes, 16-byte aligned).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct DualEditorFrameUniforms {
    pub view_proj: [[f32; 4]; 4],
    /// World-space camera eye position (`xyz`, `w = 1.0`) for 3D ribbon billboarding.
    pub camera_pos: [f32; 4],
}
