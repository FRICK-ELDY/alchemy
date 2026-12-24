//! Shader asset provider component specifications (`Assets / Shaders`, s-1041).
//!
//! Guarantees: wiring-only category module for shader asset specs.
//! Non-guarantees: shader IR compilation or WGSL / PSO generation (s-1047..s-1049).

mod shader_node;
mod shader_root;

pub use shader_node::{SHADER_NODE_COMPONENT_SPEC, SHADER_NODE_FIELD_SPECS};
pub use shader_root::{
    ShaderMode, SHADER_ROOT_COMPONENT_SPEC, SHADER_ROOT_DEFAULT_MODE, SHADER_ROOT_FIELD_SPECS,
    SHADER_ROOT_MODE_LABELS, SHADER_ROOT_SCHEMA_VERSION_V1,
};
