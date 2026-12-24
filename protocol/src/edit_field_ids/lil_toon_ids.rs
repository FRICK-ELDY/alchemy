//! `LilToonMaterial` (`ComponentKind = 39` → band `3900..=3999`) wire field IDs (s-1043 / s-1044 / s-1045 / s-1046).
//!
//! Guarantees:
//! - All constants belong strictly to band `3900..=3999` (`39 * 100 + local_idx`) and are
//!   re-exported individually under [`crate::edit_field_id`].
//!
//! Non-guarantees:
//! - Value encoding/decoding or range validation (see `alchemy-shared-sim` `LILTOON_MATERIAL_FIELD_SPECS`).

// --- Core lighting (s-1043: 3900..=3915) ---
/// LilToon base color multiplier (`4×f32` LE Linear RGBA, each in `0.0..=1.0`; default `[1, 1, 1, 1]` · s-1043).
pub const LILTOON_BASE_COLOR: u32 = 3900;
/// LilToon shader `ComponentRef` (`u64` LE; `0` = unset / default lilToon pipeline, accepts `ComponentRole::Shader` · s-1043).
pub const LILTOON_SHADER_REF: u32 = 3901;
/// LilToon 1st shadow tint (`4×f32` LE Linear RGBA, each in `0.0..=1.0`; default `[0.65, 0.62, 0.72, 1.0]` · s-1043).
pub const LILTOON_SHADOW_COLOR: u32 = 3902;
/// LilToon 1st shadow strength (`f32` LE, `0.0..=1.0`; default `1.0` · s-1043).
pub const LILTOON_SHADOW_STRENGTH: u32 = 3903;
/// LilToon 1st shadow ramp border in signed `N·L` (`f32` LE, `-1.0..=1.0`; default `0.0` · s-1043).
pub const LILTOON_SHADOW_BORDER: u32 = 3904;
/// LilToon 1st shadow ramp blur width (`f32` LE, `0.001..=1.0`; default `0.08` · s-1043).
pub const LILTOON_SHADOW_BLUR: u32 = 3905;
/// LilToon 2nd shadow tint (`4×f32` LE Linear RGBA, each in `0.0..=1.0`; default `[0.42, 0.38, 0.52, 1.0]` · s-1043).
pub const LILTOON_SHADOW_2ND_COLOR: u32 = 3906;
/// LilToon 2nd shadow strength (`f32` LE, `0.0..=1.0`; default `0.0` · s-1043).
pub const LILTOON_SHADOW_2ND_STRENGTH: u32 = 3907;
/// LilToon 2nd shadow ramp border in signed `N·L` (`f32` LE, `-1.0..=1.0`; default `-0.25` · s-1043).
pub const LILTOON_SHADOW_2ND_BORDER: u32 = 3908;
/// LilToon 2nd shadow ramp blur width (`f32` LE, `0.001..=1.0`; default `0.1` · s-1043).
pub const LILTOON_SHADOW_2ND_BLUR: u32 = 3909;
/// LilToon unlit blend factor (`f32` LE, `0.0..=1.0`; `0` = lit, `1` = unlit; default `0.0` · s-1043).
pub const LILTOON_AS_UNLIT: u32 = 3910;
/// LilToon ambient / environment light contribution (`f32` LE, `0.0..=1.0`; default `1.0` · s-1043).
pub const LILTOON_AMBIENT_STRENGTH: u32 = 3911;
/// LilToon minimum light color clamp (`f32` LE, `0.0..=1.0`; default `0.05` · s-1043).
pub const LILTOON_LIGHT_MIN_LIMIT: u32 = 3912;
/// LilToon maximum light color clamp (`f32` LE, `0.0..=10.0`; default `1.0` · s-1043).
pub const LILTOON_LIGHT_MAX_LIMIT: u32 = 3913;
/// LilToon main directional light color contribution in shadow (`f32` LE, `0.0..=1.0`; `0` = luma only, `1` = full RGB; default `1.0` · s-1043).
pub const LILTOON_SHADOW_MAIN_STRENGTH: u32 = 3914;
/// LilToon emissive radiance (`4×f32` LE, non-negative Linear RGB + optional HDR intensity multiplier `w`; default `[0, 0, 0, 0]` · s-1043).
pub const LILTOON_EMISSIVE_RGBA: u32 = 3915;

// --- Texture slots, normal scale, and main UV transform (s-1044: 3916..=3922) ---
/// LilToon BaseColor `Texture2D` `ComponentRef` (`u64` LE; `0` = unset / fallback, accepts `ComponentRole::Texture` · s-1044).
pub const LILTOON_BASE_COLOR_TEX: u32 = 3916;
/// LilToon tangent-space Normal `Texture2D` `ComponentRef` (`u64` LE; `0` = unset / flat normal, accepts `ComponentRole::Texture` · s-1044).
pub const LILTOON_NORMAL_TEX: u32 = 3917;
/// LilToon ShadowMask `Texture2D` `ComponentRef` (`u64` LE; `0` = unset / white, accepts `ComponentRole::Texture` · s-1044).
pub const LILTOON_SHADOW_MASK_TEX: u32 = 3918;
/// LilToon Emission `Texture2D` `ComponentRef` (`u64` LE; `0` = unset / white, accepts `ComponentRole::Texture` · s-1044).
pub const LILTOON_EMISSION_TEX: u32 = 3919;
/// LilToon AlphaMask `Texture2D` `ComponentRef` (`u64` LE; `0` = unset / white, accepts `ComponentRole::Texture` · s-1044).
pub const LILTOON_ALPHA_MASK_TEX: u32 = 3920;
/// LilToon tangent-space normal perturbation scale (`f32` LE, `0.0..=2.0`; default `1.0` · s-1044).
pub const LILTOON_NORMAL_SCALE: u32 = 3921;
/// LilToon main UV scale & offset `[scale_x, scale_y, offset_x, offset_y]` (`4×f32` LE, finite in `-1000.0..=1000.0`; default `[1, 1, 0, 0]` · s-1044).
pub const LILTOON_MAIN_UV_SCALE_OFFSET: u32 = 3922;

// --- Rim light, MatCap blend, and Toon Specular (s-1045: 3923..=3939) ---
/// LilToon Fresnel rim color (`4×f32` LE Linear RGBA, each in `0.0..=1.0`; default `[1, 1, 1, 1]` · s-1045).
pub const LILTOON_RIM_COLOR: u32 = 3923;
/// LilToon Fresnel rim intensity (`f32` LE, `0.0..=4.0`; default `0.35` · s-1045).
pub const LILTOON_RIM_STRENGTH: u32 = 3924;
/// LilToon Fresnel rim exponent (`f32` LE, `0.5..=32.0`; default `4.0` · s-1045).
pub const LILTOON_RIM_POWER: u32 = 3925;
/// LilToon rim ramp border (`f32` LE, `0.0..=1.0`; default `0.0` · s-1045).
pub const LILTOON_RIM_BORDER: u32 = 3926;
/// LilToon rim ramp blur width (`f32` LE, `0.001..=1.0`; default `1.0` · s-1045).
pub const LILTOON_RIM_BLUR: u32 = 3927;
/// LilToon backlight direction mask strength (`f32` LE, `0.0..=1.0`; `0` = omni, `1` = backlight only; default `0.0` · s-1045).
pub const LILTOON_RIM_DIR_MASK: u32 = 3928;
/// LilToon rim shade darkening strength (`f32` LE, `0.0..=1.0`; default `0.0` · s-1045).
pub const LILTOON_RIM_SHADE_STRENGTH: u32 = 3929;
/// LilToon MatCap `Texture2D` `ComponentRef` (`u64` LE; `0` = unset / white fallback, accepts `ComponentRole::Texture` · s-1045).
pub const LILTOON_MATCAP_TEX: u32 = 3930;
/// LilToon MatCap tint (`4×f32` LE Linear RGBA, each in `0.0..=1.0`; default `[1, 1, 1, 1]` · s-1045).
pub const LILTOON_MATCAP_COLOR: u32 = 3931;
/// LilToon MatCap strength (`f32` LE, `0.0..=2.0`; default `0.0` · s-1045).
pub const LILTOON_MATCAP_STRENGTH: u32 = 3932;
/// LilToon MatCap blend mode (`u32` LE enum: `0 = Add`, `1 = Multiply`, `2 = Screen`; default `0` · s-1045).
pub const LILTOON_MATCAP_BLEND_MODE: u32 = 3933;
/// LilToon MatCap mask strength (`f32` LE, `0.0..=1.0`; default `1.0` · s-1045).
pub const LILTOON_MATCAP_MASK_STRENGTH: u32 = 3934;
/// LilToon Toon Specular tint (`4×f32` LE Linear RGBA, each in `0.0..=1.0`; default `[1, 1, 1, 1]` · s-1045).
pub const LILTOON_SPECULAR_COLOR: u32 = 3935;
/// LilToon Toon Specular intensity (`f32` LE, `0.0..=4.0`; default `0.0` · s-1045).
pub const LILTOON_SPECULAR_STRENGTH: u32 = 3936;
/// LilToon Toon Specular `N·H` border (`f32` LE, `0.0..=1.0`; default `0.5` · s-1045).
pub const LILTOON_SPECULAR_BORDER: u32 = 3937;
/// LilToon Toon Specular blur width (`f32` LE, `0.001..=1.0`; default `0.1` · s-1045).
pub const LILTOON_SPECULAR_BLUR: u32 = 3938;
/// LilToon Toon Specular metallic tint contribution (`f32` LE, `0.0..=1.0`; default `0.0` · s-1045).
pub const LILTOON_SPECULAR_METALLIC: u32 = 3939;

// --- Render mode, culling, alpha cutoff, and outline extensions (s-1046: 3940..=3947) ---
/// LilToon render mode (`u32` LE enum: `0 = Opaque`, `1 = Cutout`, `2 = Transparent`; default `0` · s-1046).
pub const LILTOON_RENDER_MODE: u32 = 3940;
/// LilToon face culling mode (`u32` LE enum: `0 = Back`, `1 = Front`, `2 = Off`; default `0` · s-1046).
pub const LILTOON_CULL_MODE: u32 = 3941;
/// LilToon Cutout alpha threshold (`f32` LE, `0.0..=1.0`; default `0.5` · s-1046).
pub const LILTOON_ALPHA_CUTOFF: u32 = 3942;
/// LilToon outline tint (`4×f32` LE Linear RGBA, each in `0.0..=1.0`; default `[0.08, 0.06, 0.09, 1.0]` · s-1046).
pub const LILTOON_OUTLINE_COLOR: u32 = 3943;
/// LilToon world-space outline extrusion width in meters (`f32` LE, `0.0..=0.25`; default `0.005` · s-1046).
pub const LILTOON_OUTLINE_WIDTH: u32 = 3944;
/// LilToon camera-distance outline width scaling factor (`f32` LE, `0.0..=1.0`; default `0.0` · s-1046).
pub const LILTOON_OUTLINE_DISTANCE_SCALE: u32 = 3945;
/// LilToon outline base-color multiplication mix factor (`f32` LE, `0.0..=1.0`; default `0.0` · s-1046).
pub const LILTOON_OUTLINE_BASE_COLOR_MIX: u32 = 3946;
/// LilToon outline width mask `Texture2D` `ComponentRef` (`u64` LE; `0` = unset / white fallback, accepts `ComponentRole::Texture` · s-1046).
pub const LILTOON_OUTLINE_WIDTH_MASK_TEX: u32 = 3947;
