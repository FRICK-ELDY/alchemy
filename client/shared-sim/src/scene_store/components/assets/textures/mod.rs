//! Texture asset component specifications (`Assets / Textures`, s-1042).
//!
//! Guarantees: wiring-only category module for texture asset specs.
//! Non-guarantees: image decoding, network fetching, or GPU texture allocation.

mod texture_2d;

pub use texture_2d::{
    TextureColorSpace, TextureFilterMode, TextureWrapMode, TEXTURE_2D_COLOR_SPACE_LABELS,
    TEXTURE_2D_COMPONENT_SPEC, TEXTURE_2D_DEFAULT_COLOR_SPACE, TEXTURE_2D_DEFAULT_FILTER_MODE,
    TEXTURE_2D_DEFAULT_WRAP_MODE, TEXTURE_2D_FIELD_SPECS, TEXTURE_2D_FILTER_MODE_LABELS,
    TEXTURE_2D_WRAP_MODE_LABELS,
};
