//! `LilToonMaterial` field resolution into [`MaterialToonUniform`] / [`MaterialPbsUniform`]
//! and [`LilToonTextureSlots`] (s-1043 / s-1044).
//!
//! Guarantees:
//! - Resolves committed SceneStore values, `PendingEditOverlay`, `InspectorDraft`, and
//!   Ring 2 volatile `emissive_overrides` against `(mat_owner, mat_cid)` without PSO rebuild.
//! - Resolves all 5 `ComponentRole::Texture` slot refs (`BaseColorTex`, `NormalTex`,
//!   `ShadowMaskTex`, `EmissionTex`, `AlphaMaskTex`) fail-closed to `None` (1×1 fallback)
//!   when unset, detached, disabled, non-live, wrong-role, or carrying an invalid URI.
//! - Defaults to the Toon pipeline; honors an explicit valid `LILTOON_SHADER_REF` pointing to
//!   a live `ShaderRoot` (`ShaderMode::Pbs` / `DualAst` fall back safely to PBS).

use alchemy_client_core::material::{MaterialPbsUniform, MaterialToonUniform};
use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    resolve_component_ref_by_role, texture_2d_asset_view, ComponentKind, ComponentRole, FieldSpec,
    PropValue, ShaderMode, LILTOON_DEFAULT_AMBIENT_STRENGTH, LILTOON_DEFAULT_AS_UNLIT,
    LILTOON_DEFAULT_BASE_COLOR, LILTOON_DEFAULT_EMISSIVE_RGBA, LILTOON_DEFAULT_LIGHT_MAX_LIMIT,
    LILTOON_DEFAULT_LIGHT_MIN_LIMIT, LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET,
    LILTOON_DEFAULT_NORMAL_SCALE, LILTOON_DEFAULT_SHADOW_2ND_BLUR,
    LILTOON_DEFAULT_SHADOW_2ND_BORDER, LILTOON_DEFAULT_SHADOW_2ND_COLOR,
    LILTOON_DEFAULT_SHADOW_2ND_STRENGTH, LILTOON_DEFAULT_SHADOW_BLUR,
    LILTOON_DEFAULT_SHADOW_BORDER, LILTOON_DEFAULT_SHADOW_COLOR,
    LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH, LILTOON_DEFAULT_SHADOW_STRENGTH,
    LILTOON_MATERIAL_FIELD_SPECS, SHADER_ROOT_FIELD_SPECS, SHADER_ROOT_SCHEMA_VERSION_V1,
};

use super::texture_cache::TextureCacheKey;

/// Resolved `Texture2D` cache keys for the 5 lilToon texture slots (s-1044).
///
/// `None` denotes an unset, disabled, detached, wrong-role, or invalid reference that
/// falls back safely to the slot's 1×1 default texture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LilToonTextureSlots {
    pub base_color: Option<TextureCacheKey>,
    pub normal: Option<TextureCacheKey>,
    pub shadow_mask: Option<TextureCacheKey>,
    pub emission: Option<TextureCacheKey>,
    pub alpha_mask: Option<TextureCacheKey>,
}

impl LilToonTextureSlots {
    /// True when no texture slot references a valid `Texture2D` asset.
    #[inline]
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.base_color.is_none()
            && self.normal.is_none()
            && self.shadow_mask.is_none()
            && self.emission.is_none()
            && self.alpha_mask.is_none()
    }
}

#[inline]
fn lil_toon_field_spec(field_id: u32) -> Option<&'static FieldSpec> {
    if let Some(idx) = field_id.checked_sub(edit_field_id::LILTOON_BASE_COLOR) {
        if let Some(spec) = LILTOON_MATERIAL_FIELD_SPECS.get(idx as usize) {
            if spec.field_id == field_id {
                return Some(spec);
            }
        }
    }
    LILTOON_MATERIAL_FIELD_SPECS
        .iter()
        .find(|spec| spec.field_id == field_id)
}

#[inline]
fn shader_root_field_spec(field_id: u32) -> Option<&'static FieldSpec> {
    SHADER_ROOT_FIELD_SPECS
        .iter()
        .find(|spec| spec.field_id == field_id)
}

pub(super) enum ResolvedLilToonSlot {
    Toon(MaterialToonUniform),
    Pbs(MaterialPbsUniform),
}

pub(super) fn resolve_lil_toon_slot(
    scene: &alchemy_shared_sim::SceneStore,
    pending: &alchemy_client_core::pending_edits::PendingEditOverlay,
    draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
    emissive_overrides: Option<(u64, &std::collections::HashMap<u64, [f32; 3]>)>,
    entity_id: u32,
    mat_owner: u32,
    mat_cid: u64,
) -> (ResolvedLilToonSlot, LilToonTextureSlots) {
    let read_lil_toon = |field_id: u32| -> Option<PropValue> {
        lil_toon_field_spec(field_id).map(|spec| {
            crate::spatial_lens::frame_view::resolve_component_field(
                scene, pending, draft, mat_owner, mat_cid, spec,
            )
        })
    };
    let read_shader_root = |owner: u32, cid: u64, field_id: u32| -> Option<PropValue> {
        shader_root_field_spec(field_id).map(|spec| {
            crate::spatial_lens::frame_view::resolve_component_field(
                scene, pending, draft, owner, cid, spec,
            )
        })
    };
    let read_f32 = |field_id: u32, default: f32| -> f32 {
        match read_lil_toon(field_id) {
            Some(PropValue::F32(v)) => v,
            _ => default,
        }
    };
    let read_f32x4 = |field_id: u32, default: [f32; 4]| -> [f32; 4] {
        match read_lil_toon(field_id) {
            Some(PropValue::F32x4(v)) => v,
            _ => default,
        }
    };

    // Resolve optional `LILTOON_SHADER_REF`; unset / invalid defaults to Toon pipeline.
    let shader_ref = match read_lil_toon(edit_field_id::LILTOON_SHADER_REF) {
        Some(PropValue::ComponentRef(r)) => r,
        _ => 0,
    };
    let resolved_mode = (shader_ref != 0)
        .then(|| resolve_component_ref_by_role(scene, Some(ComponentRole::Shader), shader_ref))
        .flatten()
        .and_then(|shader_cid| {
            let shader_rec = scene.component(shader_cid)?;
            if shader_rec.kind != ComponentKind::ShaderRoot {
                return None;
            }
            let schema_ver = match read_shader_root(
                shader_rec.owner,
                shader_cid,
                edit_field_id::SHADER_ROOT_SCHEMA_VERSION,
            ) {
                Some(PropValue::U32(v)) => v,
                _ => return None,
            };
            if schema_ver != SHADER_ROOT_SCHEMA_VERSION_V1 {
                return None;
            }
            let mode_raw = match read_shader_root(
                shader_rec.owner,
                shader_cid,
                edit_field_id::SHADER_ROOT_MODE,
            ) {
                Some(PropValue::U32(m)) => m,
                _ => return None,
            };
            ShaderMode::from_u32(mode_raw)
        });

    let node_color = scene
        .node_color_rgba(entity_id)
        .unwrap_or([1.0, 1.0, 1.0, 1.0]);
    let mat_base = read_f32x4(
        edit_field_id::LILTOON_BASE_COLOR,
        LILTOON_DEFAULT_BASE_COLOR,
    );
    let base_color_factor = [
        node_color[0] * mat_base[0],
        node_color[1] * mat_base[1],
        node_color[2] * mat_base[2],
        node_color[3] * mat_base[3],
    ];

    let emissive_rgba = read_f32x4(
        edit_field_id::LILTOON_EMISSIVE_RGBA,
        LILTOON_DEFAULT_EMISSIVE_RGBA,
    );
    let emissive_scale = if emissive_rgba[3].is_finite() && emissive_rgba[3] > 0.0 {
        emissive_rgba[3]
    } else {
        1.0
    };
    let mut emissive_factor = [
        emissive_rgba[0] * emissive_scale,
        emissive_rgba[1] * emissive_scale,
        emissive_rgba[2] * emissive_scale,
        0.0,
    ];
    if let Some((_, map)) = emissive_overrides {
        if let Some(ov) = map.get(&mat_cid) {
            if ov.iter().all(|v| v.is_finite()) {
                emissive_factor = [ov[0].max(0.0), ov[1].max(0.0), ov[2].max(0.0), 0.0];
            }
        }
    }

    if matches!(resolved_mode, Some(ShaderMode::Pbs | ShaderMode::DualAst)) {
        return (
            ResolvedLilToonSlot::Pbs(
                MaterialPbsUniform {
                    base_color_factor,
                    emissive_factor,
                    ..Default::default()
                }
                .sanitized(),
            ),
            LilToonTextureSlots::default(),
        );
    }

    let shadow_color = read_f32x4(
        edit_field_id::LILTOON_SHADOW_COLOR,
        LILTOON_DEFAULT_SHADOW_COLOR,
    );
    let shadow_strength = read_f32(
        edit_field_id::LILTOON_SHADOW_STRENGTH,
        LILTOON_DEFAULT_SHADOW_STRENGTH,
    );
    let shadow_border = read_f32(
        edit_field_id::LILTOON_SHADOW_BORDER,
        LILTOON_DEFAULT_SHADOW_BORDER,
    );
    let shadow_blur = read_f32(
        edit_field_id::LILTOON_SHADOW_BLUR,
        LILTOON_DEFAULT_SHADOW_BLUR,
    );
    let shadow_2nd_color = read_f32x4(
        edit_field_id::LILTOON_SHADOW_2ND_COLOR,
        LILTOON_DEFAULT_SHADOW_2ND_COLOR,
    );
    let shadow_2nd_strength = read_f32(
        edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
        LILTOON_DEFAULT_SHADOW_2ND_STRENGTH,
    );
    let shadow_2nd_border = read_f32(
        edit_field_id::LILTOON_SHADOW_2ND_BORDER,
        LILTOON_DEFAULT_SHADOW_2ND_BORDER,
    );
    let shadow_2nd_blur = read_f32(
        edit_field_id::LILTOON_SHADOW_2ND_BLUR,
        LILTOON_DEFAULT_SHADOW_2ND_BLUR,
    );
    let as_unlit = read_f32(edit_field_id::LILTOON_AS_UNLIT, LILTOON_DEFAULT_AS_UNLIT);
    let ambient_strength = read_f32(
        edit_field_id::LILTOON_AMBIENT_STRENGTH,
        LILTOON_DEFAULT_AMBIENT_STRENGTH,
    );
    let light_min_limit = read_f32(
        edit_field_id::LILTOON_LIGHT_MIN_LIMIT,
        LILTOON_DEFAULT_LIGHT_MIN_LIMIT,
    );
    let light_max_limit = read_f32(
        edit_field_id::LILTOON_LIGHT_MAX_LIMIT,
        LILTOON_DEFAULT_LIGHT_MAX_LIMIT,
    );
    let shadow_main_strength = read_f32(
        edit_field_id::LILTOON_SHADOW_MAIN_STRENGTH,
        LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH,
    );
    let normal_scale = read_f32(
        edit_field_id::LILTOON_NORMAL_SCALE,
        LILTOON_DEFAULT_NORMAL_SCALE,
    );
    let main_uv_st = read_f32x4(
        edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET,
        LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET,
    );

    let resolve_tex = |field_id: u32| -> Option<TextureCacheKey> {
        let tex_ref = match read_lil_toon(field_id) {
            Some(PropValue::ComponentRef(r)) => r,
            _ => 0,
        };
        if tex_ref == 0 {
            return None;
        }
        let tex_cid = resolve_component_ref_by_role(scene, Some(ComponentRole::Texture), tex_ref)?;
        let view = texture_2d_asset_view(scene, tex_cid)?;
        Some(TextureCacheKey::new(view.blake3, view.color_space))
    };
    let texture_slots = LilToonTextureSlots {
        base_color: resolve_tex(edit_field_id::LILTOON_BASE_COLOR_TEX),
        normal: resolve_tex(edit_field_id::LILTOON_NORMAL_TEX),
        shadow_mask: resolve_tex(edit_field_id::LILTOON_SHADOW_MASK_TEX),
        emission: resolve_tex(edit_field_id::LILTOON_EMISSION_TEX),
        alpha_mask: resolve_tex(edit_field_id::LILTOON_ALPHA_MASK_TEX),
    };

    let default_toon = MaterialToonUniform::default();
    let toon = MaterialToonUniform {
        base_color_factor,
        shade_color: [
            shadow_color[0],
            shadow_color[1],
            shadow_color[2],
            shadow_strength,
        ],
        emissive_factor,
        toon_params: [
            shadow_border,
            shadow_blur,
            default_toon.toon_params[2],
            default_toon.toon_params[3],
        ],
        shade_2nd_color: [
            shadow_2nd_color[0],
            shadow_2nd_color[1],
            shadow_2nd_color[2],
            shadow_2nd_strength,
        ],
        shade_2nd_params: [
            shadow_2nd_border,
            shadow_2nd_blur,
            as_unlit,
            ambient_strength,
        ],
        lighting_params: [
            light_min_limit,
            light_max_limit,
            shadow_main_strength,
            normal_scale,
        ],
        main_uv_st,
        ..default_toon
    }
    .sanitized();

    (ResolvedLilToonSlot::Toon(toon), texture_slots)
}
