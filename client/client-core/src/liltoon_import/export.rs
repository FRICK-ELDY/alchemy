//! Alchemy `MaterialToonUniform` and `SceneStore` `(edit_field_id, PropValue)` export (s-1053).
//!
//! # Guarantees
//! - [`LilToonImportResult::to_toon_uniform`] matches `client/app/src/material/lil_toon.rs`
//!   field packing and [`MaterialToonUniform::sanitized`].
//! - [`LilToonImportResult::to_field_entries`] emits wire `(edit_field_id, PropValue)` pairs
//!   passing `alchemy_shared_sim::LILTOON_MATERIAL_FIELD_SPECS` validators.

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{LilToonRenderMode, MatCapBlendMode, PropValue};

use crate::material::{
    MaterialToonUniform, MATCAP_BLEND_ADD, MATCAP_BLEND_MULTIPLY, MATCAP_BLEND_SCREEN,
    TOON_RENDER_MODE_CUTOUT, TOON_RENDER_MODE_OPAQUE, TOON_RENDER_MODE_TRANSPARENT,
};

use super::contract::LilToonImportResult;

impl LilToonImportResult {
    /// Pack [`Self::material`] into a sanitized [`MaterialToonUniform`] matching
    /// `client/app/src/material/lil_toon.rs`.
    #[must_use]
    pub fn to_toon_uniform(&self) -> MaterialToonUniform {
        let m = self.material;
        let emissive_scale = if m.emissive_rgba[3].is_finite() && m.emissive_rgba[3] > 0.0 {
            m.emissive_rgba[3]
        } else {
            1.0
        };
        let emissive_factor = [
            m.emissive_rgba[0] * emissive_scale,
            m.emissive_rgba[1] * emissive_scale,
            m.emissive_rgba[2] * emissive_scale,
            0.0,
        ];
        let matcap_blend = match m.matcap_blend_mode {
            MatCapBlendMode::Add => MATCAP_BLEND_ADD,
            MatCapBlendMode::Multiply => MATCAP_BLEND_MULTIPLY,
            MatCapBlendMode::Screen => MATCAP_BLEND_SCREEN,
        };
        let render_mode = match m.render_mode {
            LilToonRenderMode::Opaque => TOON_RENDER_MODE_OPAQUE,
            LilToonRenderMode::Cutout => TOON_RENDER_MODE_CUTOUT,
            LilToonRenderMode::Transparent => TOON_RENDER_MODE_TRANSPARENT,
        };
        MaterialToonUniform {
            base_color_factor: m.base_color,
            shade_color: [
                m.shadow_color[0],
                m.shadow_color[1],
                m.shadow_color[2],
                m.shadow_strength,
            ],
            rim_color: [m.rim_color[0], m.rim_color[1], m.rim_color[2], m.rim_power],
            emissive_factor,
            outline_color: [
                m.outline_color[0],
                m.outline_color[1],
                m.outline_color[2],
                m.outline_width,
            ],
            toon_params: [
                m.shadow_border,
                m.shadow_blur,
                m.rim_strength,
                m.matcap_strength,
            ],
            matcap_color: [
                m.matcap_color[0],
                m.matcap_color[1],
                m.matcap_color[2],
                matcap_blend,
            ],
            shade_2nd_color: [
                m.shadow_2nd_color[0],
                m.shadow_2nd_color[1],
                m.shadow_2nd_color[2],
                m.shadow_2nd_strength,
            ],
            shade_2nd_params: [
                m.shadow_2nd_border,
                m.shadow_2nd_blur,
                m.as_unlit,
                m.ambient_strength,
            ],
            lighting_params: [
                m.light_min_limit,
                m.light_max_limit,
                m.shadow_main_strength,
                m.normal_scale,
            ],
            main_uv_st: m.main_uv_scale_offset,
            rim_params: [
                m.rim_border,
                m.rim_blur,
                m.rim_dir_mask,
                m.rim_shade_strength,
            ],
            specular_color: [
                m.specular_color[0],
                m.specular_color[1],
                m.specular_color[2],
                m.specular_strength,
            ],
            specular_params: [
                m.specular_border,
                m.specular_blur,
                m.specular_metallic,
                m.matcap_mask_strength,
            ],
            alpha_outline_params: [
                m.alpha_cutoff,
                render_mode,
                m.outline_distance_scale,
                m.outline_base_color_mix,
            ],
        }
        .sanitized()
    }

    /// Export all scalar/vector/enum `LilToonMaterial` properties as wire `(edit_field_id, PropValue)`
    /// pairs ready for `SceneStore` component initialization (texture refs stay unset/`0` until bound).
    #[must_use]
    pub fn to_field_entries(&self) -> Vec<(u32, PropValue)> {
        let m = self.material;
        vec![
            (
                edit_field_id::LILTOON_BASE_COLOR,
                PropValue::F32x4(m.base_color),
            ),
            (
                edit_field_id::LILTOON_SHADOW_COLOR,
                PropValue::F32x4(m.shadow_color),
            ),
            (
                edit_field_id::LILTOON_SHADOW_STRENGTH,
                PropValue::F32(m.shadow_strength),
            ),
            (
                edit_field_id::LILTOON_SHADOW_BORDER,
                PropValue::F32(m.shadow_border),
            ),
            (
                edit_field_id::LILTOON_SHADOW_BLUR,
                PropValue::F32(m.shadow_blur),
            ),
            (
                edit_field_id::LILTOON_SHADOW_2ND_COLOR,
                PropValue::F32x4(m.shadow_2nd_color),
            ),
            (
                edit_field_id::LILTOON_SHADOW_2ND_STRENGTH,
                PropValue::F32(m.shadow_2nd_strength),
            ),
            (
                edit_field_id::LILTOON_SHADOW_2ND_BORDER,
                PropValue::F32(m.shadow_2nd_border),
            ),
            (
                edit_field_id::LILTOON_SHADOW_2ND_BLUR,
                PropValue::F32(m.shadow_2nd_blur),
            ),
            (edit_field_id::LILTOON_AS_UNLIT, PropValue::F32(m.as_unlit)),
            (
                edit_field_id::LILTOON_AMBIENT_STRENGTH,
                PropValue::F32(m.ambient_strength),
            ),
            (
                edit_field_id::LILTOON_LIGHT_MIN_LIMIT,
                PropValue::F32(m.light_min_limit),
            ),
            (
                edit_field_id::LILTOON_LIGHT_MAX_LIMIT,
                PropValue::F32(m.light_max_limit),
            ),
            (
                edit_field_id::LILTOON_SHADOW_MAIN_STRENGTH,
                PropValue::F32(m.shadow_main_strength),
            ),
            (
                edit_field_id::LILTOON_EMISSIVE_RGBA,
                PropValue::F32x4(m.emissive_rgba),
            ),
            (
                edit_field_id::LILTOON_NORMAL_SCALE,
                PropValue::F32(m.normal_scale),
            ),
            (
                edit_field_id::LILTOON_MAIN_UV_SCALE_OFFSET,
                PropValue::F32x4(m.main_uv_scale_offset),
            ),
            (
                edit_field_id::LILTOON_RIM_COLOR,
                PropValue::F32x4(m.rim_color),
            ),
            (
                edit_field_id::LILTOON_RIM_STRENGTH,
                PropValue::F32(m.rim_strength),
            ),
            (
                edit_field_id::LILTOON_RIM_POWER,
                PropValue::F32(m.rim_power),
            ),
            (
                edit_field_id::LILTOON_RIM_BORDER,
                PropValue::F32(m.rim_border),
            ),
            (edit_field_id::LILTOON_RIM_BLUR, PropValue::F32(m.rim_blur)),
            (
                edit_field_id::LILTOON_RIM_DIR_MASK,
                PropValue::F32(m.rim_dir_mask),
            ),
            (
                edit_field_id::LILTOON_RIM_SHADE_STRENGTH,
                PropValue::F32(m.rim_shade_strength),
            ),
            (
                edit_field_id::LILTOON_MATCAP_COLOR,
                PropValue::F32x4(m.matcap_color),
            ),
            (
                edit_field_id::LILTOON_MATCAP_STRENGTH,
                PropValue::F32(m.matcap_strength),
            ),
            (
                edit_field_id::LILTOON_MATCAP_BLEND_MODE,
                PropValue::U32(m.matcap_blend_mode.as_u32()),
            ),
            (
                edit_field_id::LILTOON_MATCAP_MASK_STRENGTH,
                PropValue::F32(m.matcap_mask_strength),
            ),
            (
                edit_field_id::LILTOON_SPECULAR_COLOR,
                PropValue::F32x4(m.specular_color),
            ),
            (
                edit_field_id::LILTOON_SPECULAR_STRENGTH,
                PropValue::F32(m.specular_strength),
            ),
            (
                edit_field_id::LILTOON_SPECULAR_BORDER,
                PropValue::F32(m.specular_border),
            ),
            (
                edit_field_id::LILTOON_SPECULAR_BLUR,
                PropValue::F32(m.specular_blur),
            ),
            (
                edit_field_id::LILTOON_SPECULAR_METALLIC,
                PropValue::F32(m.specular_metallic),
            ),
            (
                edit_field_id::LILTOON_RENDER_MODE,
                PropValue::U32(m.render_mode.as_u32()),
            ),
            (
                edit_field_id::LILTOON_CULL_MODE,
                PropValue::U32(m.cull_mode.as_u32()),
            ),
            (
                edit_field_id::LILTOON_ALPHA_CUTOFF,
                PropValue::F32(m.alpha_cutoff),
            ),
            (
                edit_field_id::LILTOON_OUTLINE_COLOR,
                PropValue::F32x4(m.outline_color),
            ),
            (
                edit_field_id::LILTOON_OUTLINE_WIDTH,
                PropValue::F32(m.outline_width),
            ),
            (
                edit_field_id::LILTOON_OUTLINE_DISTANCE_SCALE,
                PropValue::F32(m.outline_distance_scale),
            ),
            (
                edit_field_id::LILTOON_OUTLINE_BASE_COLOR_MIX,
                PropValue::F32(m.outline_base_color_mix),
            ),
        ]
    }
}
