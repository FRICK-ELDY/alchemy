//! CPU mesh representations, procedural primitives, attribute sanitization, and BLAKE3 verification.
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Every procedural mesh provides valid CCW outward winding, unit normals, tangents, UV0,
//!   and explicit [`CpuMeshSubmesh`] draw ranges.
//!
//! Non-guarantees:
//! - GLB parsing or GPU buffer upload (see [`super::glb_decode`] and `scene::mesh_gpu`).

mod shapes;
mod types;

pub use shapes::{
    placeholder_error_mesh, unit_cone_cpu_mesh, unit_cube_cpu_mesh, unit_octahedron_cpu_mesh,
    unit_sphere_cpu_mesh,
};
pub use types::{
    blake3_hex, compute_vertex_normals, empty_shell_mesh, sanitize_normal, sanitize_tangent,
    sanitize_uv, verify_blake3, CpuMesh, CpuMeshSubmesh, CpuRgbaImage, CpuSubmesh, CpuTexturedMesh,
    RigNode, COIN_BLAKE3_HEX, DEFAULT_NORMAL, DEFAULT_TANGENT,
};
pub(super) use types::{framing_radius, framing_radius_rigged};
