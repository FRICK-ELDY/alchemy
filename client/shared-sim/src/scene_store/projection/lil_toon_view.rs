//! Projection helper for [`ComponentKind::LilToonMaterial`] into [`LilToonMaterialView`] (s-1043).

use alchemy_protocol::edit_field_id;

use super::super::op::PropValue;
use super::super::registry::{
    ComponentKind, LilToonMaterialView, LILTOON_DEFAULT_AMBIENT_STRENGTH, LILTOON_DEFAULT_AS_UNLIT,
    LILTOON_DEFAULT_BASE_COLOR, LILTOON_DEFAULT_EMISSIVE_RGBA, LILTOON_DEFAULT_LIGHT_MAX_LIMIT,
    LILTOON_DEFAULT_LIGHT_MIN_LIMIT, LILTOON_DEFAULT_MAIN_UV_SCALE_OFFSET,
    LILTOON_DEFAULT_NORMAL_SCALE, LILTOON_DEFAULT_SHADOW_2ND_BLUR,
    LILTOON_DEFAULT_SHADOW_2ND_BORDER, LILTOON_DEFAULT_SHADOW_2ND_COLOR,
    LILTOON_DEFAULT_SHADOW_2ND_STRENGTH, LILTOON_DEFAULT_SHADOW_BLUR,
    LILTOON_DEFAULT_SHADOW_BORDER, LILTOON_DEFAULT_SHADOW_COLOR,
    LILTOON_DEFAULT_SHADOW_MAIN_STRENGTH, LILTOON_DEFAULT_SHADOW_STRENGTH,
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
    };
    view.is_valid().then_some(view)
}
