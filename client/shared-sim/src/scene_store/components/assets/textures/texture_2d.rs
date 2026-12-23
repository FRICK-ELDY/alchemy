//! `Texture2D` asset component specification (`Assets / Textures`, s-1042).
//!
//! Guarantees:
//! - Declares [`TEXTURE_2D_COMPONENT_SPEC`] referencing an immutable content-addressed texture via
//!   federated `alch://` Asset URI (`""` unset, `alch:///blob/<64-hex>`, or
//!   `alch://<authority>/blob/<64-hex>`), together with color space, wrap mode, and filter mode.
//! - Field IDs reside in the `ComponentKind::Texture2D = 38` band (`3800..=3899`).
//! - Wire decode normalizes authority and 64-hex digest to lowercase and rejects invalid URIs or
//!   unknown enum discriminants fail-closed.
//!
//! Non-guarantees:
//! - Network resolution, image decoding, or GPU texture cache management (see `client/app`).

use alchemy_protocol::{
    edit_field_id, texture_color_space, texture_filter_mode, texture_wrap_mode,
};

use super::super::super::super::PropValue;
use super::super::super::catalog::ComponentKind;
use super::super::super::roles::ComponentRole;
use super::super::super::spec::{
    decode_asset_uri_prop, decode_u32_prop, encode_asset_uri_prop, encode_u32_prop,
    validate_asset_uri, ComponentCategory, ComponentSpec, FieldSpec, FieldValueKind,
};

/// Color space encoding of a [`ComponentKind::Texture2D`] asset (s-1042).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextureColorSpace {
    /// Perceptual sRGB color texture (e.g. BaseColor / Emission).
    #[default]
    Srgb = texture_color_space::SRGB,
    /// Linear data texture (e.g. Normal map / ShadowMask / AlphaMask / Roughness).
    Linear = texture_color_space::LINEAR,
}

impl TextureColorSpace {
    /// Parse from wire `u32` discriminant (unknown values fail closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            texture_color_space::SRGB => Some(Self::Srgb),
            texture_color_space::LINEAR => Some(Self::Linear),
            _ => None,
        }
    }

    /// Convert to wire `u32` discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Texture coordinate wrap mode of a [`ComponentKind::Texture2D`] asset (s-1042).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextureWrapMode {
    /// Tile seamlessly across `[0, 1]`.
    #[default]
    Repeat = texture_wrap_mode::REPEAT,
    /// Clamp UV coordinates to edge texels.
    Clamp = texture_wrap_mode::CLAMP,
    /// Mirror-repeat across `[0, 1]`.
    Mirror = texture_wrap_mode::MIRROR,
}

impl TextureWrapMode {
    /// Parse from wire `u32` discriminant (unknown values fail closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            texture_wrap_mode::REPEAT => Some(Self::Repeat),
            texture_wrap_mode::CLAMP => Some(Self::Clamp),
            texture_wrap_mode::MIRROR => Some(Self::Mirror),
            _ => None,
        }
    }

    /// Convert to wire `u32` discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Texture sampling filter mode of a [`ComponentKind::Texture2D`] asset (s-1042).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextureFilterMode {
    /// Bilinear interpolation.
    #[default]
    Linear = texture_filter_mode::LINEAR,
    /// Nearest-neighbor (point) sampling.
    Nearest = texture_filter_mode::NEAREST,
}

impl TextureFilterMode {
    /// Parse from wire `u32` discriminant (unknown values fail closed to `None`).
    #[inline]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            texture_filter_mode::LINEAR => Some(Self::Linear),
            texture_filter_mode::NEAREST => Some(Self::Nearest),
            _ => None,
        }
    }

    /// Convert to wire `u32` discriminant.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Inspector labels for [`edit_field_id::TEXTURE_2D_COLOR_SPACE`].
pub static TEXTURE_2D_COLOR_SPACE_LABELS: &[&str] = &["sRGB", "Linear"];
/// Inspector labels for [`edit_field_id::TEXTURE_2D_WRAP_MODE`].
pub static TEXTURE_2D_WRAP_MODE_LABELS: &[&str] = &["Repeat", "Clamp", "Mirror"];
/// Inspector labels for [`edit_field_id::TEXTURE_2D_FILTER_MODE`].
pub static TEXTURE_2D_FILTER_MODE_LABELS: &[&str] = &["Linear", "Nearest"];

/// Default wire value for [`edit_field_id::TEXTURE_2D_COLOR_SPACE`] (`sRGB`).
pub const TEXTURE_2D_DEFAULT_COLOR_SPACE: u32 = texture_color_space::SRGB;
/// Default wire value for [`edit_field_id::TEXTURE_2D_WRAP_MODE`] (`Repeat`).
pub const TEXTURE_2D_DEFAULT_WRAP_MODE: u32 = texture_wrap_mode::REPEAT;
/// Default wire value for [`edit_field_id::TEXTURE_2D_FILTER_MODE`] (`Linear`).
pub const TEXTURE_2D_DEFAULT_FILTER_MODE: u32 = texture_filter_mode::LINEAR;

fn validate_texture_color_space(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(raw) if texture_color_space::is_valid(*raw))
}

fn validate_texture_wrap_mode(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(raw) if texture_wrap_mode::is_valid(*raw))
}

fn validate_texture_filter_mode(v: &PropValue) -> bool {
    matches!(v, PropValue::U32(raw) if texture_filter_mode::is_valid(*raw))
}

/// Sparse field specifications for [`ComponentKind::Texture2D`].
pub static TEXTURE_2D_FIELD_SPECS: &[FieldSpec] = &[
    FieldSpec {
        field_id: edit_field_id::TEXTURE_2D_ASSET_URI,
        label: "Asset URI",
        kind: FieldValueKind::AssetUri,
        default_value: || PropValue::Bytes(Vec::new()),
        validate: validate_asset_uri,
        wire_encode: encode_asset_uri_prop,
        wire_decode: decode_asset_uri_prop,
    },
    FieldSpec {
        field_id: edit_field_id::TEXTURE_2D_COLOR_SPACE,
        label: "Color Space",
        kind: FieldValueKind::U32Enum {
            labels: TEXTURE_2D_COLOR_SPACE_LABELS,
        },
        default_value: || PropValue::U32(TEXTURE_2D_DEFAULT_COLOR_SPACE),
        validate: validate_texture_color_space,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::TEXTURE_2D_WRAP_MODE,
        label: "Wrap Mode",
        kind: FieldValueKind::U32Enum {
            labels: TEXTURE_2D_WRAP_MODE_LABELS,
        },
        default_value: || PropValue::U32(TEXTURE_2D_DEFAULT_WRAP_MODE),
        validate: validate_texture_wrap_mode,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
    FieldSpec {
        field_id: edit_field_id::TEXTURE_2D_FILTER_MODE,
        label: "Filter Mode",
        kind: FieldValueKind::U32Enum {
            labels: TEXTURE_2D_FILTER_MODE_LABELS,
        },
        default_value: || PropValue::U32(TEXTURE_2D_DEFAULT_FILTER_MODE),
        validate: validate_texture_filter_mode,
        wire_encode: encode_u32_prop,
        wire_decode: decode_u32_prop,
    },
];

/// Static component specification for [`ComponentKind::Texture2D`].
pub static TEXTURE_2D_COMPONENT_SPEC: ComponentSpec = ComponentSpec {
    kind: ComponentKind::Texture2D,
    title: "Texture2D",
    role: ComponentRole::Texture,
    category: ComponentCategory::Assets,
    category_path: &["Assets", "Textures"],
    arena_summary_bit: None,
    fields: TEXTURE_2D_FIELD_SPECS,
};
