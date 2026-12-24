//! Projection helper for [`ComponentKind::LilToonMaterial`] into [`LilToonMaterialView`] (s-1043 / s-1044 / s-1045 / s-1046).

use alchemy_protocol::edit_field_id;

use super::super::op::PropValue;
use super::super::registry::{
    ComponentKind, LilToonCullMode, LilToonMaterialView, LilToonRenderMode, MatCapBlendMode,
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
};
use super::super::store::SceneStore;
use super::super::ComponentId;

#[inline]
fn f32_or_default(value: Option<&PropValue>, default: f32) -> Option<f32> {
    match value {
        Some(PropValue::F32(v)) => Some(*v),
        None => Some(default),
        Some(_) => None,
    }
}

#[inline]
fn f32x4_or_default(value: Option<&PropValue>, default: [f32; 4]) -> Option<[f32; 4]> {
    match value {
        Some(PropValue::F32x4(v)) => Some(*v),
        None => Some(default),
        Some(_) => None,
    }
}

#[inline]
fn u32_or_default(value: Option<&PropValue>, default: u32) -> Option<u32> {
    match value {
        Some(PropValue::U32(v)) => Some(*v),
        None => Some(default),
        Some(_) => None,
    }
}

#[inline]
fn comp_ref_or_default(value: Option<&PropValue>) -> Option<u64> {
    match value {
        Some(PropValue::ComponentRef(r)) => Some(*r),
        None => Some(0),
        Some(_) => None,
    }
}

/// Extract a validated [`LilToonMaterialView`] from a live, enabled
/// [`ComponentKind::LilToonMaterial`] component (s-1043).
pub fn lil_toon_material_view(
    store: &SceneStore,
    component_id: ComponentId,
) -> Option<LilToonMaterialView> {
    let rec = store.component(component_id)?;
    if !(rec.attached
        && rec.enabled
        && store.is_live(rec.owner)
        && rec.kind == ComponentKind::LilToonMaterial)
    {
        return None;
    }
    let view = LilToonMaterialView {
        base_color: f32x4_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_BASE_COLOR),
            LILTOON_DEFAULT_BASE_COLOR,
        )?,
        shader_ref: comp_ref_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADER_REF),
        )?,
        shadow_color: f32x4_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_COLOR),
            LILTOON_DEFAULT_SHADOW_COLOR,
        )?,
        shadow_strength: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_STRENGTH),
            LILTOON_DEFAULT_SHADOW_STRENGTH,
        )?,
        shadow_border: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_BORDER),
            LILTOON_DEFAULT_SHADOW_BORDER,
        )?,
        shadow_blur: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_BLUR),
            LILTOON_DEFAULT_SHADOW_BLUR,
        )?,
        shadow_2nd_color: f32x4_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_2ND_COLOR),
            LILTOON_DEFAULT_SHADOW_2ND_COLOR,
        )?,
        shadow_2nd_strength: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_2ND_STRENGTH),
            LILTOON_DEFAULT_SHADOW_2ND_STRENGTH,
        )?,
        shadow_2nd_border: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_2ND_BORDER),
            LILTOON_DEFAULT_SHADOW_2ND_BORDER,
        )?,
        shadow_2nd_blur: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_2ND_BLUR),
            LILTOON_DEFAULT_SHADOW_2ND_BLUR,
        )?,
        as_unlit: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_AS_UNLIT),
            LILTOON_DEFAULT_AS_UNLIT,
        )?,
        ambient_strength: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_AMBIENT_STRENGTH),
            LILTOON_DEFAULT_AMBIENT_STRENGTH,
        )?,
        light_min_limit: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_LIGHT_MIN_LIMIT),
            LILTOON_DEFAULT_LIGHT_MIN_LIMIT,
        )?,
        light_max_limit: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_LIGHT_MAX_LIMIT),
            LILTOON_DEFAULT_LIGHT_MAX_LIMIT,
        )?,
        shadow_main_strength: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_MAIN_STRENGTH),
            LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH,
        )?,
        emissive_rgba: f32x4_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_EMISSIVE_RGBA),
            LILTOON_DEFAULT_EMISSIVE_RGBA,
        )?,
        base_color_tex: comp_ref_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_BASE_COLOR_TEX),
        )?,
        normal_tex: comp_ref_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_NORMAL_TEX),
        )?,
        shadow_mask_tex: comp_ref_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SHADOW_MASK_TEX),
        )?,
        emission_tex: comp_ref_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_EMISSION_TEX),
        )?,
        alpha_mask_tex: comp_ref_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_ALPHA_MASK_TEX),
        )?,
        normal_scale: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_NORMAL_SCALE),
            LILTOON_DEFAULT_NORMAL_SCALE,
        )?,
        main_uv_scale_offset: f32x4_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET),
            LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET,
        )?,
        rim_color: f32x4_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_RIM_COLOR),
            LILTOON_DEFAULT_RIM_COLOR,
        )?,
        rim_strength: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_RIM_STRENGTH),
            LILTOON_DEFAULT_RIM_STRENGTH,
        )?,
        rim_power: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_RIM_POWER),
            LILTOON_DEFAULT_RIM_POWER,
        )?,
        rim_border: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_RIM_BORDER),
            LILTOON_DEFAULT_RIM_BORDER,
        )?,
        rim_blur: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_RIM_BLUR),
            LILTOON_DEFAULT_RIM_BLUR,
        )?,
        rim_dir_mask: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_RIM_DIR_MASK),
            LILTOON_DEFAULT_RIM_DIR_MASK,
        )?,
        rim_shade_strength: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_RIM_SHADE_STRENGTH),
            LILTOON_DEFAULT_RIM_SHADE_STRENGTH,
        )?,
        matcap_tex: comp_ref_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_MATCAP_TEX),
        )?,
        matcap_color: f32x4_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_MATCAP_COLOR),
            LILTOON_DEFAULT_MATCAP_COLOR,
        )?,
        matcap_strength: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_MATCAP_STRENGTH),
            LILTOON_DEFAULT_MATCAP_STRENGTH,
        )?,
        matcap_blend_mode: MatCapBlendMode::from_u32(u32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_MATCAP_BLEND_MODE),
            LILTOON_DEFAULT_MATCAP_BLEND_MODE,
        )?)?,
        matcap_mask_strength: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_MATCAP_MASK_STRENGTH),
            LILTOON_DEFAULT_MATCAP_MASK_STRENGTH,
        )?,
        specular_color: f32x4_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SPECULAR_COLOR),
            LILTOON_DEFAULT_SPECULAR_COLOR,
        )?,
        specular_strength: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SPECULAR_STRENGTH),
            LILTOON_DEFAULT_SPECULAR_STRENGTH,
        )?,
        specular_border: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SPECULAR_BORDER),
            LILTOON_DEFAULT_SPECULAR_BORDER,
        )?,
        specular_blur: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SPECULAR_BLUR),
            LILTOON_DEFAULT_SPECULAR_BLUR,
        )?,
        specular_metallic: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_SPECULAR_METALLIC),
            LILTOON_DEFAULT_SPECULAR_METALLIC,
        )?,
        render_mode: LilToonRenderMode::from_u32(u32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_RENDER_MODE),
            LILTOON_DEFAULT_RENDER_MODE,
        )?)?,
        cull_mode: LilToonCullMode::from_u32(u32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_CULL_MODE),
            LILTOON_DEFAULT_CULL_MODE,
        )?)?,
        alpha_cutoff: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_ALPHA_CUTOFF),
            LILTOON_DEFAULT_ALPHA_CUTOFF,
        )?,
        outline_color: f32x4_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_OUTLINE_COLOR),
            LILTOON_DEFAULT_OUTLINE_COLOR,
        )?,
        outline_width: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_OUTLINE_WIDTH),
            LILTOON_DEFAULT_OUTLINE_WIDTH,
        )?,
        outline_distance_scale: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_OUTLINE_DISTANCE_SCALE),
            LILTOON_DEFAULT_OUTLINE_DISTANCE_SCALE,
        )?,
        outline_base_color_mix: f32_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_OUTLINE_BASE_COLOR_MIX),
            LILTOON_DEFAULT_OUTLINE_BASE_COLOR_MIX,
        )?,
        outline_width_mask_tex: comp_ref_or_default(
            store.component_property(component_id, edit_field_id::LILTOON_OUTLINE_WIDTH_MASK_TEX),
        )?,
    };
    view.is_valid().then_some(view)
}
