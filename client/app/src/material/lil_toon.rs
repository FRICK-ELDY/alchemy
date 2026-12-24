//! `LilToonMaterial` field resolution into [`MaterialToonUniform`] / [`MaterialPbsUniform`],
//! [`LilToonTextureSlots`], and [`ToonPipelineVariant`] (s-1043 / s-1044 / s-1045 / s-1046).
//!
//! Guarantees:
//! - Resolves committed SceneStore values, `PendingEditOverlay`, `InspectorDraft`, and
//!   Ring 2 volatile `emissive_overrides` against `(mat_owner, mat_cid)` without PSO rebuild.
//! - Resolves all 7 `ComponentRole::Texture` slot refs (`BaseColorTex`, `NormalTex`,
//!   `ShadowMaskTex`, `EmissionTex`, `AlphaMaskTex`, `MatCapTex`, `OutlineWidthMaskTex`)
//!   fail-closed to `None` (1×1 fallback) when unset, detached, disabled, non-live, wrong-role,
//!   or carrying an invalid URI.
//! - Resolves `(RenderMode, CullMode)` into a static [`ToonPipelineVariant`] key (unknown wire
//!   discriminants fail closed to `(Opaque, Back)`).
//! - Defaults to the Toon pipeline; honors an explicit valid `LILTOON_SHADER_REF` pointing to
//!   a live `ShaderRoot` (`ShaderMode::Pbs` -> PBS; `ShaderMode::DualAst` routes to the Dual-AST
//!   async PSO when ready with safe PBS fallback while pending/failed).

use alchemy_client_core::material::{
    MaterialPbsUniform, MaterialToonUniform, MATCAP_BLEND_ADD, MATCAP_BLEND_MULTIPLY,
    MATCAP_BLEND_SCREEN, TOON_RENDER_MODE_CUTOUT, TOON_RENDER_MODE_OPAQUE,
    TOON_RENDER_MODE_TRANSPARENT,
};
use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    resolve_component_ref_by_role, texture_2d_asset_view, ComponentKind, ComponentRole, FieldSpec,
    LilToonCullMode, LilToonRenderMode, MatCapBlendMode, PropValue, ShaderMode,
    LILTOON_DEFAULT_ALPHA_CUTOFF, LILTOON_DEFAULT_AMBIENT_STRENGTH, LILTOON_DEFAULT_AS_UNLIT,
    LILTOON_DEFAULT_BASE_COLOR, LILTOON_DEFAULT_CULL_MODE, LILTOON_DEFAULT_EMISSIVE_RGBA,
    LILTOON_DEFAULT_LIGHT_MAX_LIMIT, LILTOON_DEFAULT_LIGHT_MIN_LIMIT,
    LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET, LILTOON_DEFAULT_MATCAP_BLEND_MODE,
    LILTOON_DEFAULT_MATCAP_COLOR, LILTOON_DEFAULT_MATCAP_MASK_STRENGTH,
    LILTOON_DEFAULT_MATCAP_STRENGTH, LILTOON_DEFAULT_NORMAL_SCALE,
    LILTOON_DEFAULT_OUTLINE_BASE_COLOR_MIX, LILTOON_DEFAULT_OUTLINE_COLOR,
    LILTOON_DEFAULT_OUTLINE_DISTANCE_SCALE, LILTOON_DEFAULT_OUTLINE_WIDTH,
    LILTOON_DEFAULT_RENDER_MODE, LILTOON_DEFAULT_RIM_BLUR, LILTOON_DEFAULT_RIM_BORDER,
    LILTOON_DEFAULT_RIM_COLOR, LILTOON_DEFAULT_RIM_DIR_MASK, LILTOON_DEFAULT_RIM_POWER,
    LILTOON_DEFAULT_RIM_SHADE_STRENGTH, LILTOON_DEFAULT_RIM_STRENGTH,
    LILTOON_DEFAULT_SHADOW_2ND_BLUR, LILTOON_DEFAULT_SHADOW_2ND_BORDER,
    LILTOON_DEFAULT_SHADOW_2ND_COLOR, LILTOON_DEFAULT_SHADOW_2ND_STRENGTH,
    LILTOON_DEFAULT_SHADOW_BLUR, LILTOON_DEFAULT_SHADOW_BORDER, LILTOON_DEFAULT_SHADOW_COLOR,
    LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH, LILTOON_DEFAULT_SHADOW_STRENGTH,
    LILTOON_DEFAULT_SPECULAR_BLUR, LILTOON_DEFAULT_SPECULAR_BORDER, LILTOON_DEFAULT_SPECULAR_COLOR,
    LILTOON_DEFAULT_SPECULAR_METALLIC, LILTOON_DEFAULT_SPECULAR_STRENGTH,
    LILTOON_MATERIAL_FIELD_SPECS, SHADER_ROOT_FIELD_SPECS, SHADER_ROOT_SCHEMA_VERSION_V1,
};

use super::sync_key::ToonPipelineVariant;
use super::texture_cache::TextureCacheKey;

/// Resolved `Texture2D` cache keys for the 7 lilToon texture slots (s-1044 / s-1045 / s-1046).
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
    pub matcap: Option<TextureCacheKey>,
    pub outline_width_mask: Option<TextureCacheKey>,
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
            && self.matcap.is_none()
            && self.outline_width_mask.is_none()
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
    /// `ShaderMode::DualAst` referencing `shader_root_cid`; falls back safely to `fallback_pbs`
    /// while the async PSO compiles or if compilation fails (s-1049).
    DualAst {
        shader_root_cid: u64,
        fallback_pbs: MaterialPbsUniform,
    },
}

pub(super) fn resolve_lil_toon_slot(
    scene: &alchemy_shared_sim::SceneStore,
    pending: &alchemy_client_core::pending_edits::PendingEditOverlay,
    draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
    emissive_overrides: Option<(u64, &std::collections::HashMap<u64, [f32; 3]>)>,
    entity_id: u32,
    mat_owner: u32,
    mat_cid: u64,
) -> (
    ResolvedLilToonSlot,
    LilToonTextureSlots,
    ToonPipelineVariant,
) {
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
    let read_u32 = |field_id: u32, default: u32| -> u32 {
        match read_lil_toon(field_id) {
            Some(PropValue::U32(v)) => v,
            _ => default,
        }
    };

    // Resolve optional `LILTOON_SHADER_REF`; unset / invalid defaults to Toon pipeline.
    let shader_ref = match read_lil_toon(edit_field_id::LILTOON_SHADER_REF) {
        Some(PropValue::ComponentRef(r)) => r,
        _ => 0,
    };
    let resolved_shader = (shader_ref != 0)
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
            ShaderMode::from_u32(mode_raw).map(|m| (shader_cid, m))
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

    if let Some((shader_root_cid, mode)) = resolved_shader {
        if matches!(mode, ShaderMode::Pbs | ShaderMode::DualAst) {
            let pbs = MaterialPbsUniform {
                base_color_factor,
                emissive_factor,
                ..Default::default()
            }
            .sanitized();
            let slot = match mode {
                ShaderMode::DualAst => ResolvedLilToonSlot::DualAst {
                    shader_root_cid,
                    fallback_pbs: pbs,
                },
                _ => ResolvedLilToonSlot::Pbs(pbs),
            };
            return (
                slot,
                LilToonTextureSlots::default(),
                ToonPipelineVariant::default(),
            );
        }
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
    let rim_color = read_f32x4(edit_field_id::LILTOON_RIM_COLOR, LILTOON_DEFAULT_RIM_COLOR);
    let rim_strength = read_f32(
        edit_field_id::LILTOON_RIM_STRENGTH,
        LILTOON_DEFAULT_RIM_STRENGTH,
    );
    let rim_power = read_f32(edit_field_id::LILTOON_RIM_POWER, LILTOON_DEFAULT_RIM_POWER);
    let rim_border = read_f32(
        edit_field_id::LILTOON_RIM_BORDER,
        LILTOON_DEFAULT_RIM_BORDER,
    );
    let rim_blur = read_f32(edit_field_id::LILTOON_RIM_BLUR, LILTOON_DEFAULT_RIM_BLUR);
    let rim_dir_mask = read_f32(
        edit_field_id::LILTOON_RIM_DIR_MASK,
        LILTOON_DEFAULT_RIM_DIR_MASK,
    );
    let rim_shade_strength = read_f32(
        edit_field_id::LILTOON_RIM_SHADE_STRENGTH,
        LILTOON_DEFAULT_RIM_SHADE_STRENGTH,
    );
    let matcap_color = read_f32x4(
        edit_field_id::LILTOON_MATCAP_COLOR,
        LILTOON_DEFAULT_MATCAP_COLOR,
    );
    let matcap_strength = read_f32(
        edit_field_id::LILTOON_MATCAP_STRENGTH,
        LILTOON_DEFAULT_MATCAP_STRENGTH,
    );
    let matcap_blend_raw = read_u32(
        edit_field_id::LILTOON_MATCAP_BLEND_MODE,
        LILTOON_DEFAULT_MATCAP_BLEND_MODE,
    );
    let matcap_blend = match MatCapBlendMode::from_u32(matcap_blend_raw) {
        Some(MatCapBlendMode::Add) | None => MATCAP_BLEND_ADD,
        Some(MatCapBlendMode::Multiply) => MATCAP_BLEND_MULTIPLY,
        Some(MatCapBlendMode::Screen) => MATCAP_BLEND_SCREEN,
    };
    let matcap_mask_strength = read_f32(
        edit_field_id::LILTOON_MATCAP_MASK_STRENGTH,
        LILTOON_DEFAULT_MATCAP_MASK_STRENGTH,
    );
    let specular_color = read_f32x4(
        edit_field_id::LILTOON_SPECULAR_COLOR,
        LILTOON_DEFAULT_SPECULAR_COLOR,
    );
    let specular_strength = read_f32(
        edit_field_id::LILTOON_SPECULAR_STRENGTH,
        LILTOON_DEFAULT_SPECULAR_STRENGTH,
    );
    let specular_border = read_f32(
        edit_field_id::LILTOON_SPECULAR_BORDER,
        LILTOON_DEFAULT_SPECULAR_BORDER,
    );
    let specular_blur = read_f32(
        edit_field_id::LILTOON_SPECULAR_BLUR,
        LILTOON_DEFAULT_SPECULAR_BLUR,
    );
    let specular_metallic = read_f32(
        edit_field_id::LILTOON_SPECULAR_METALLIC,
        LILTOON_DEFAULT_SPECULAR_METALLIC,
    );
    let render_mode = LilToonRenderMode::from_u32(read_u32(
        edit_field_id::LILTOON_RENDER_MODE,
        LILTOON_DEFAULT_RENDER_MODE,
    ))
    .unwrap_or(LilToonRenderMode::Opaque);
    let cull_mode = LilToonCullMode::from_u32(read_u32(
        edit_field_id::LILTOON_CULL_MODE,
        LILTOON_DEFAULT_CULL_MODE,
    ))
    .unwrap_or(LilToonCullMode::Back);
    let render_mode_f32 = match render_mode {
        LilToonRenderMode::Opaque => TOON_RENDER_MODE_OPAQUE,
        LilToonRenderMode::Cutout => TOON_RENDER_MODE_CUTOUT,
        LilToonRenderMode::Transparent => TOON_RENDER_MODE_TRANSPARENT,
    };
    let alpha_cutoff = read_f32(
        edit_field_id::LILTOON_ALPHA_CUTOFF,
        LILTOON_DEFAULT_ALPHA_CUTOFF,
    );
    let outline_color = read_f32x4(
        edit_field_id::LILTOON_OUTLINE_COLOR,
        LILTOON_DEFAULT_OUTLINE_COLOR,
    );
    let outline_width = read_f32(
        edit_field_id::LILTOON_OUTLINE_WIDTH,
        LILTOON_DEFAULT_OUTLINE_WIDTH,
    );
    let outline_distance_scale = read_f32(
        edit_field_id::LILTOON_OUTLINE_DISTANCE_SCALE,
        LILTOON_DEFAULT_OUTLINE_DISTANCE_SCALE,
    );
    let outline_base_color_mix = read_f32(
        edit_field_id::LILTOON_OUTLINE_BASE_COLOR_MIX,
        LILTOON_DEFAULT_OUTLINE_BASE_COLOR_MIX,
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
        matcap: resolve_tex(edit_field_id::LILTOON_MATCAP_TEX),
        outline_width_mask: resolve_tex(edit_field_id::LILTOON_OUTLINE_WIDTH_MASK_TEX),
    };

    let toon = MaterialToonUniform {
        base_color_factor,
        shade_color: [
            shadow_color[0],
            shadow_color[1],
            shadow_color[2],
            shadow_strength,
        ],
        rim_color: [rim_color[0], rim_color[1], rim_color[2], rim_power],
        emissive_factor,
        outline_color: [
            outline_color[0],
            outline_color[1],
            outline_color[2],
            outline_width,
        ],
        toon_params: [shadow_border, shadow_blur, rim_strength, matcap_strength],
        matcap_color: [
            matcap_color[0],
            matcap_color[1],
            matcap_color[2],
            matcap_blend,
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
        rim_params: [rim_border, rim_blur, rim_dir_mask, rim_shade_strength],
        specular_color: [
            specular_color[0],
            specular_color[1],
            specular_color[2],
            specular_strength,
        ],
        specular_params: [
            specular_border,
            specular_blur,
            specular_metallic,
            matcap_mask_strength,
        ],
        alpha_outline_params: [
            alpha_cutoff,
            render_mode_f32,
            outline_distance_scale,
            outline_base_color_mix,
        ],
    }
    .sanitized();

    (
        ResolvedLilToonSlot::Toon(toon),
        texture_slots,
        ToonPipelineVariant {
            render_mode,
            cull_mode,
        },
    )
}
