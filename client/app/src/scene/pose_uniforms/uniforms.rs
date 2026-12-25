//! GPU vertex and world-pass uniform layouts with sRGB-to-Linear conversion.
//!
//! Guarantees: `#[repr(C)]` `Pod` / `Zeroable` layouts matching WGSL vertex attributes and
//! uniform buffer strides, plus clamped IEC 61966-2-1 sRGB → Linear color conversion.
//! Non-guarantees: wgpu buffer allocation or bind group management (see `gpu::uniform_pool`).

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct MeshVertex {
    pub(crate) position: [f32; 3],
    pub(crate) normal: [f32; 3],
    pub(crate) tangent: [f32; 4],
    pub(crate) uv0: [f32; 2],
}

/// World-pass uniforms (x0091). `pack_index == PACK_INDEX_MODEL_OVERRIDE` → `model_override`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Uniforms {
    pub view_proj: [[f32; 4]; 4],
    pub color: [f32; 4],
    pub scale_mul: [f32; 3],
    pub pack_index: u32,
    pub extra_rot: [f32; 4],
    pub model_override: [[f32; 4]; 4],
    /// `x` = draw opacity `0.0..=1.0` (screen-door dither in `fs_main`; the opaque pipeline has
    /// no alpha blending). `y` = `1.0` when the shader must encode Linear→sRGB (non-sRGB target),
    /// `0.0` when the render target is already sRGB (hardware encodes).
    /// `z` = co-editing presence outline mode (S10: `0.0` none, `1.0` self, `2.0` peer).
    /// `w` = `1.0` during planar mirror reflection pass (`det(view) < 0` flips `front_facing`).
    pub opacity: [f32; 4],
    /// `xyz` = world-space camera position for specular view vector `V`. `w` = `0.0`.
    pub camera_pos: [f32; 4],
}

/// IEC 61966-2-1 sRGB → Linear channel conversion (clamped to `[0, 1]`, non-finite → `0.0`).
#[inline]
pub(in crate::scene) fn srgb_to_linear_channel(c: f32) -> f32 {
    if !c.is_finite() {
        return 0.0;
    }
    let x = c.clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Convert sRGB RGBA to Linear RGB + preserved alpha for GPU uniform upload.
#[inline]
pub(in crate::scene) fn srgb_rgba_to_linear(rgba: [f32; 4]) -> [f32; 4] {
    [
        srgb_to_linear_channel(rgba[0]),
        srgb_to_linear_channel(rgba[1]),
        srgb_to_linear_channel(rgba[2]),
        if rgba[3].is_finite() {
            rgba[3].clamp(0.0, 1.0)
        } else {
            1.0
        },
    ]
}

impl Uniforms {
    /// Fully opaque (`x = 1.0`), hardware sRGB target (`y = 0.0`).
    const OPAQUE: [f32; 4] = [1.0, 0.0, 0.0, 0.0];

    pub(in crate::scene) fn identity_rot() -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    /// Floor / CPU-TRS fallback: full model in `model_override`. `color` is sRGB RGBA.
    pub(crate) fn with_model(view_proj: Mat4, model: Mat4, color: [f32; 4]) -> Self {
        Self {
            view_proj: view_proj.to_cols_array_2d(),
            color: srgb_rgba_to_linear(color),
            scale_mul: [1.0, 1.0, 1.0],
            pack_index: crate::sync::epoch_view::PACK_INDEX_MODEL_OVERRIDE,
            extra_rot: Self::identity_rot(),
            model_override: model.to_cols_array_2d(),
            opacity: Self::OPAQUE,
            camera_pos: [0.0; 4],
        }
    }

    /// Set world-space camera position for PBS specular evaluation (non-finite → origin).
    pub(crate) fn with_camera_pos(mut self, pos: Vec3) -> Self {
        let p = if pos.is_finite() { pos } else { Vec3::ZERO };
        self.camera_pos = [p.x, p.y, p.z, 0.0];
        self
    }

    /// Same uniforms drawn with `opacity` (clamped; non-finite → `0.0`, i.e. not drawn).
    pub(in crate::scene) fn with_opacity(mut self, opacity: f32) -> Self {
        let o = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.opacity[0] = o;
        self
    }

    /// Set whether `fs_main` must apply Linear→sRGB encoding (true for non-sRGB targets).
    pub(in crate::scene) fn with_encode_srgb(mut self, encode_srgb: bool) -> Self {
        self.opacity[1] = if encode_srgb { 1.0 } else { 0.0 };
        self
    }

    /// Set co-editing SoftLease presence outline mode (S10: `0.0` none, `1.0` self, `2.0` peer).
    pub(in crate::scene) fn with_presence_outline(mut self, mode: f32) -> Self {
        self.opacity[2] = if mode.is_finite() { mode } else { 0.0 };
        self
    }

    /// Flip fragment `front_facing` normal interpretation during planar mirror reflection passes
    /// (`det(view) < 0` reverses screen-space triangle winding).
    pub(in crate::scene) fn with_mirror_winding(mut self, mirrored: bool) -> Self {
        self.opacity[3] = if mirrored { 1.0 } else { 0.0 };
        self
    }

    /// Epoch `out[pack_index]` TRS × `scale_mul` × `extra_rot`.
    pub(in crate::scene) fn with_epoch(
        view_proj: Mat4,
        pack_index: u32,
        scale_mul: Vec3,
        extra_rot: glam::Quat,
        color: [f32; 4],
    ) -> Self {
        Self {
            view_proj: view_proj.to_cols_array_2d(),
            color: srgb_rgba_to_linear(color),
            scale_mul: scale_mul.to_array(),
            pack_index,
            extra_rot: [extra_rot.x, extra_rot.y, extra_rot.z, extra_rot.w],
            model_override: Mat4::IDENTITY.to_cols_array_2d(),
            opacity: Self::OPAQUE,
            camera_pos: [0.0; 4],
        }
    }
}
