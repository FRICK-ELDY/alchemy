//! Deterministic typed dynamic shader parameter overrides for `Material` components (s-1050).
//!
//! # Guarantees
//! - Canonical binary pack encoding (`ADPM` v1) strictly sorted by parameter identifier ascending
//!   (`BTreeMap`), guaranteeing identical bytes independent of insertion order.
//! - Fail-closed decode & validation against protocol ceilings (`MAX_MATERIAL_DYNAMIC_PARAMS_BYTES`,
//!   `MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES`, identifier syntax, finite floats, exact length).
//! - Schema reconciliation (`pack_dual_ast_uniform_bytes`, `resolve_dual_ast_texture_refs`,
//!   `resolve_effective_param_value`, `resolve_effective_texture_ref`):
//!   - Keys removed from the referenced `ShaderParamSchema` are ignored fail-closed.
//!   - Keys newly added to the referenced `ShaderParamSchema` fall back to shader defaults.
//!   - Type mismatches between an override entry and the declared schema type fail closed to
//!     shader defaults.
//!
//! # Non-guarantees
//! - GPU uniform buffer / bind group uploads (see `client/app/src/material/` & `scene/gpu/`).
//! - Inspector UI rendering or scrub drafts (see `client/app/src/spatial_lens/`).

#![forbid(unsafe_code)]

use std::collections::BTreeMap;

use alchemy_protocol::{
    is_valid_material_dynamic_param_name, MATERIAL_DYNAMIC_PARAMS_HEADER_BYTES,
    MATERIAL_DYNAMIC_PARAMS_MAGIC, MATERIAL_DYNAMIC_PARAMS_VERSION,
    MATERIAL_DYNAMIC_PARAM_TAG_COLOR, MATERIAL_DYNAMIC_PARAM_TAG_FLOAT,
    MATERIAL_DYNAMIC_PARAM_TAG_TEXTURE_REF, MATERIAL_DYNAMIC_PARAM_TAG_VEC4,
    MAX_MATERIAL_DYNAMIC_PARAMS_BYTES, MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES,
    MAX_MATERIAL_DYNAMIC_PARAM_NAME_BYTES,
};

use crate::scene_store::ComponentId;

use super::budget::MAX_SHADER_TEX_SLOTS;
use super::schema::{ShaderParamDecl, ShaderParamSchema, ShaderTextureDecl};
use super::types::ShaderValueType;
use super::wgsl_emit::ShaderUniformLayout;

/// One typed dynamic shader parameter override stored on a `Material` component (s-1050).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DynamicParamValue {
    /// Scalar `f32` override (finite).
    Float(f32),
    /// Linear RGBA color override (`4×f32`, all finite).
    Color([f32; 4]),
    /// `vec4<f32>` override (`4×f32`, all finite).
    Vec4([f32; 4]),
    /// `Texture2D` `ComponentRef` override (`0` = explicitly cleared / unset).
    TextureRef(ComponentId),
}

impl DynamicParamValue {
    /// True when all floating-point lanes are finite (`TextureRef` is always valid).
    #[inline]
    #[must_use]
    pub fn is_finite(self) -> bool {
        match self {
            Self::Float(v) => v.is_finite(),
            Self::Color(v) | Self::Vec4(v) => v.iter().all(|x| x.is_finite()),
            Self::TextureRef(_) => true,
        }
    }

    #[inline]
    const fn wire_tag(self) -> u8 {
        match self {
            Self::Float(_) => MATERIAL_DYNAMIC_PARAM_TAG_FLOAT,
            Self::Color(_) => MATERIAL_DYNAMIC_PARAM_TAG_COLOR,
            Self::Vec4(_) => MATERIAL_DYNAMIC_PARAM_TAG_VEC4,
            Self::TextureRef(_) => MATERIAL_DYNAMIC_PARAM_TAG_TEXTURE_REF,
        }
    }

    #[inline]
    const fn wire_payload_len(self) -> usize {
        match self {
            Self::Float(_) => 4,
            Self::Color(_) | Self::Vec4(_) => 16,
            Self::TextureRef(_) => 8,
        }
    }
}

/// Fail-closed error returned when encoding or decoding [`MaterialDynamicParams`] (s-1050).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DynamicParamsError {
    /// Parameter identifier violated `[A-Za-z_][A-Za-z0-9_]*` or length `1..=64`.
    InvalidName,
    /// A float lane was `NaN` or `±Inf`.
    NonFiniteFloat,
    /// Entry count exceeded [`MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES`] or was `0` with a header.
    EntryCountInvalid,
    /// Encoded or decoded byte length exceeded [`MAX_MATERIAL_DYNAMIC_PARAMS_BYTES`].
    PayloadTooLarge,
    /// Header magic, version, tag, ordering, duplicate name, or frame length was malformed.
    MalformedFormat,
}

/// Canonical per-material map of dynamic shader parameter overrides (s-1050).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaterialDynamicParams {
    entries: BTreeMap<String, DynamicParamValue>,
}

impl MaterialDynamicParams {
    /// Construct an empty override table.
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// True when no overrides are present.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of stored overrides.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Look up one override by canonical parameter identifier.
    #[inline]
    #[must_use]
    pub fn get(&self, name: &str) -> Option<DynamicParamValue> {
        self.entries.get(name).copied()
    }

    /// Insert or replace one override, rejecting invalid identifiers, non-finite values, or
    /// entry-count overflow fail-closed.
    pub fn set(
        &mut self,
        name: impl Into<String>,
        value: DynamicParamValue,
    ) -> Result<(), DynamicParamsError> {
        let name = name.into();
        if !is_valid_material_dynamic_param_name(&name) {
            return Err(DynamicParamsError::InvalidName);
        }
        if !value.is_finite() {
            return Err(DynamicParamsError::NonFiniteFloat);
        }
        if !self.entries.contains_key(&name)
            && self.entries.len() >= MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES
        {
            return Err(DynamicParamsError::EntryCountInvalid);
        }
        self.entries.insert(name, value);
        Ok(())
    }

    /// Remove an override by parameter identifier. Returns `true` if an entry was removed.
    #[inline]
    pub fn remove(&mut self, name: &str) -> bool {
        self.entries.remove(name).is_some()
    }

    /// Iterate over overrides in canonical ascending name order.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = (&str, DynamicParamValue)> {
        self.entries.iter().map(|(k, &v)| (k.as_str(), v))
    }

    /// Encode into the canonical wire binary pack (`ADPM` v1, empty = `Vec::new()`).
    pub fn encode(&self) -> Result<Vec<u8>, DynamicParamsError> {
        if self.entries.is_empty() {
            return Ok(Vec::new());
        }
        if self.entries.len() > MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES {
            return Err(DynamicParamsError::EntryCountInvalid);
        }

        let mut total_bytes = MATERIAL_DYNAMIC_PARAMS_HEADER_BYTES;
        for (name, &value) in &self.entries {
            if !is_valid_material_dynamic_param_name(name) {
                return Err(DynamicParamsError::InvalidName);
            }
            if !value.is_finite() {
                return Err(DynamicParamsError::NonFiniteFloat);
            }
            total_bytes = total_bytes
                .saturating_add(1)
                .saturating_add(name.len())
                .saturating_add(1)
                .saturating_add(value.wire_payload_len());
            if total_bytes > MAX_MATERIAL_DYNAMIC_PARAMS_BYTES {
                return Err(DynamicParamsError::PayloadTooLarge);
            }
        }

        let mut out = Vec::with_capacity(total_bytes);
        out.extend_from_slice(&MATERIAL_DYNAMIC_PARAMS_MAGIC);
        out.push(MATERIAL_DYNAMIC_PARAMS_VERSION);
        out.push(self.entries.len() as u8);
        for (name, &value) in &self.entries {
            out.push(name.len() as u8);
            out.extend_from_slice(name.as_bytes());
            out.push(value.wire_tag());
            match value {
                DynamicParamValue::Float(v) => {
                    out.extend_from_slice(&canonical_f32(v).to_le_bytes());
                }
                DynamicParamValue::Color(arr) | DynamicParamValue::Vec4(arr) => {
                    for lane in arr {
                        out.extend_from_slice(&canonical_f32(lane).to_le_bytes());
                    }
                }
                DynamicParamValue::TextureRef(cid) => {
                    out.extend_from_slice(&cid.to_le_bytes());
                }
            }
        }
        Ok(out)
    }

    /// Decode a canonical wire binary pack (`ADPM` v1) fail-closed.
    pub fn decode(bytes: &[u8]) -> Result<Self, DynamicParamsError> {
        if bytes.is_empty() {
            return Ok(Self::new());
        }
        if bytes.len() > MAX_MATERIAL_DYNAMIC_PARAMS_BYTES {
            return Err(DynamicParamsError::PayloadTooLarge);
        }
        if bytes.len() < MATERIAL_DYNAMIC_PARAMS_HEADER_BYTES {
            return Err(DynamicParamsError::MalformedFormat);
        }
        if bytes[0..4] != MATERIAL_DYNAMIC_PARAMS_MAGIC
            || bytes[4] != MATERIAL_DYNAMIC_PARAMS_VERSION
        {
            return Err(DynamicParamsError::MalformedFormat);
        }
        let entry_count = usize::from(bytes[5]);
        if entry_count == 0 || entry_count > MAX_MATERIAL_DYNAMIC_PARAM_ENTRIES {
            return Err(DynamicParamsError::EntryCountInvalid);
        }

        let mut cursor = MATERIAL_DYNAMIC_PARAMS_HEADER_BYTES;
        let mut entries = BTreeMap::new();
        let mut prev_name: Option<String> = None;

        for _ in 0..entry_count {
            if cursor >= bytes.len() {
                return Err(DynamicParamsError::MalformedFormat);
            }
            let name_len = usize::from(bytes[cursor]);
            cursor += 1;
            if name_len == 0
                || name_len > MAX_MATERIAL_DYNAMIC_PARAM_NAME_BYTES
                || cursor + name_len >= bytes.len()
            {
                return Err(DynamicParamsError::MalformedFormat);
            }
            let name = core::str::from_utf8(&bytes[cursor..cursor + name_len])
                .map_err(|_| DynamicParamsError::MalformedFormat)?;
            if !is_valid_material_dynamic_param_name(name) {
                return Err(DynamicParamsError::InvalidName);
            }
            if let Some(ref prev) = prev_name {
                if prev.as_str() >= name {
                    return Err(DynamicParamsError::MalformedFormat);
                }
            }
            cursor += name_len;

            let tag = bytes[cursor];
            cursor += 1;
            let value = match tag {
                MATERIAL_DYNAMIC_PARAM_TAG_FLOAT => {
                    let v = read_finite_f32(bytes, &mut cursor)?;
                    DynamicParamValue::Float(v)
                }
                MATERIAL_DYNAMIC_PARAM_TAG_COLOR => {
                    let arr = read_finite_f32x4(bytes, &mut cursor)?;
                    DynamicParamValue::Color(arr)
                }
                MATERIAL_DYNAMIC_PARAM_TAG_VEC4 => {
                    let arr = read_finite_f32x4(bytes, &mut cursor)?;
                    DynamicParamValue::Vec4(arr)
                }
                MATERIAL_DYNAMIC_PARAM_TAG_TEXTURE_REF => {
                    if cursor + 8 > bytes.len() {
                        return Err(DynamicParamsError::MalformedFormat);
                    }
                    let raw: [u8; 8] = bytes[cursor..cursor + 8]
                        .try_into()
                        .map_err(|_| DynamicParamsError::MalformedFormat)?;
                    cursor += 8;
                    DynamicParamValue::TextureRef(u64::from_le_bytes(raw))
                }
                _ => return Err(DynamicParamsError::MalformedFormat),
            };
            let owned_name = name.to_owned();
            prev_name = Some(owned_name.clone());
            entries.insert(owned_name, value);
        }

        if cursor != bytes.len() {
            return Err(DynamicParamsError::MalformedFormat);
        }
        Ok(Self { entries })
    }
}

/// Resolve the effective 4-lane value for `decl` by applying matching finite overrides from
/// `overrides` and failing closed to `decl.default_value` when absent or type-mismatched (s-1050).
#[must_use]
pub fn resolve_effective_param_value(
    decl: &ShaderParamDecl,
    overrides: &MaterialDynamicParams,
) -> [f32; 4] {
    let default = sanitize_f32x4(decl.default_value);
    match (decl.value_type, overrides.get(&decl.name)) {
        (ShaderValueType::Float, Some(DynamicParamValue::Float(v))) if v.is_finite() => {
            [v, 0.0, 0.0, 0.0]
        }
        (ShaderValueType::Color, Some(DynamicParamValue::Color(arr)))
        | (ShaderValueType::Vec4, Some(DynamicParamValue::Vec4(arr)))
            if arr.iter().all(|x| x.is_finite()) =>
        {
            arr
        }
        _ => default,
    }
}

/// Resolve the effective `Texture2D` `ComponentId` for `decl` by applying a matching `TextureRef`
/// override or falling back to `decl.default_texture_ref` when absent or type-mismatched (s-1050).
#[must_use]
pub fn resolve_effective_texture_ref(
    decl: &ShaderTextureDecl,
    overrides: &MaterialDynamicParams,
) -> ComponentId {
    match overrides.get(&decl.name) {
        Some(DynamicParamValue::TextureRef(cid)) => cid,
        _ => decl.default_texture_ref,
    }
}

/// Reconcile `overrides` against `schema.textures` into dense texture slot `ComponentId`s (s-1050).
///
/// Unknown keys in `overrides` are ignored; missing keys fall back to `default_texture_ref`.
#[must_use]
pub fn resolve_dual_ast_texture_refs(
    schema: &ShaderParamSchema,
    overrides: &MaterialDynamicParams,
) -> [ComponentId; MAX_SHADER_TEX_SLOTS] {
    let mut slots = [0u64; MAX_SHADER_TEX_SLOTS];
    for decl in &schema.textures {
        let slot = decl.tex_slot as usize;
        if slot >= MAX_SHADER_TEX_SLOTS {
            continue;
        }
        slots[slot] = resolve_effective_texture_ref(decl, overrides);
    }
    slots
}

/// Pack `layout` into a little-endian GPU uniform byte buffer of length `layout.total_size`,
/// applying type-matching finite entries from `overrides`, ignoring unknown keys, and falling
/// back to `field.default_value` for missing or mismatched entries (s-1050).
#[must_use]
pub fn pack_dual_ast_uniform_bytes(
    layout: &ShaderUniformLayout,
    overrides: &MaterialDynamicParams,
) -> Vec<u8> {
    let mut buf = vec![0u8; layout.total_size as usize];
    for field in &layout.fields {
        let start = field.byte_offset as usize;
        match field.value_type {
            ShaderValueType::Float if start.checked_add(4).is_some_and(|end| end <= buf.len()) => {
                let val = match overrides.get(&field.name) {
                    Some(DynamicParamValue::Float(v)) if v.is_finite() => v,
                    _ => finite_or_zero(field.default_value[0]),
                };
                buf[start..start + 4].copy_from_slice(&val.to_le_bytes());
            }
            ShaderValueType::Color if start.checked_add(16).is_some_and(|end| end <= buf.len()) => {
                let arr = match overrides.get(&field.name) {
                    Some(DynamicParamValue::Color(v)) if v.iter().all(|x| x.is_finite()) => v,
                    _ => sanitize_f32x4(field.default_value),
                };
                write_f32x4(&mut buf, start, arr);
            }
            ShaderValueType::Vec4 if start.checked_add(16).is_some_and(|end| end <= buf.len()) => {
                let arr = match overrides.get(&field.name) {
                    Some(DynamicParamValue::Vec4(v)) if v.iter().all(|x| x.is_finite()) => v,
                    _ => sanitize_f32x4(field.default_value),
                };
                write_f32x4(&mut buf, start, arr);
            }
            _ => {}
        }
    }
    buf
}

#[inline]
fn canonical_f32(v: f32) -> f32 {
    if v == 0.0 {
        0.0
    } else {
        v
    }
}

#[inline]
fn finite_or_zero(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

#[inline]
fn sanitize_f32x4(arr: [f32; 4]) -> [f32; 4] {
    [
        finite_or_zero(arr[0]),
        finite_or_zero(arr[1]),
        finite_or_zero(arr[2]),
        finite_or_zero(arr[3]),
    ]
}

#[inline]
fn write_f32x4(buf: &mut [u8], start: usize, arr: [f32; 4]) {
    for (lane, &val) in arr.iter().enumerate() {
        let dst = start + lane * 4;
        buf[dst..dst + 4].copy_from_slice(&finite_or_zero(val).to_le_bytes());
    }
}

fn read_finite_f32(bytes: &[u8], cursor: &mut usize) -> Result<f32, DynamicParamsError> {
    if *cursor + 4 > bytes.len() {
        return Err(DynamicParamsError::MalformedFormat);
    }
    let raw: [u8; 4] = bytes[*cursor..*cursor + 4]
        .try_into()
        .map_err(|_| DynamicParamsError::MalformedFormat)?;
    *cursor += 4;
    let v = f32::from_le_bytes(raw);
    if !v.is_finite() {
        return Err(DynamicParamsError::NonFiniteFloat);
    }
    Ok(v)
}

fn read_finite_f32x4(bytes: &[u8], cursor: &mut usize) -> Result<[f32; 4], DynamicParamsError> {
    let mut arr = [0.0f32; 4];
    for slot in &mut arr {
        *slot = read_finite_f32(bytes, cursor)?;
    }
    Ok(arr)
}
