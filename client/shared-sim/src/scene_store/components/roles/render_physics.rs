//! Rendering, shader, texture, and physics body value-type views (`s-770 / s-1041 / s-1103`).
//!
//! Guarantees:
//! - Zero-allocation `Copy` views over Ring 1 `Material` / `MeshRenderer` / `RigidBody` /
//!   `ShaderRoot` / `Texture2D` components without leaking render-layer concepts.
//! - [`ResolvedRendererView::material_ref_for_slot`] resolves per-submesh material slots with
//!   deterministic fallback to the primary valid `material_id` (and `None` when unresolved).
//!
//! Non-guarantees:
//! - Geometry or role definitions (see `geometry`).

use super::super::assets::{
    LilToonMaterialView, ShaderMode, TextureColorSpace, TextureFilterMode, TextureWrapMode,
};
use super::super::physics::RigidBodyMotionType;
use super::geometry::MeshAssetView;
use crate::scene_store::ComponentId;

/// Ring 1 value-type view over any enabled [`super::ComponentRole::Material`] component (s-770 / s-1043).
// Copy value-type view (zero heap allocation); Boxing `LilToonMaterialView` would break `Copy`.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MaterialAssetView {
    /// PBS / Toon metallic material (`ComponentKind::Material` / `"PBS Metallic"`).
    PbsMetallic {
        shader: u32,
        metallic: f32,
        roughness: f32,
        emissive_rgba: [f32; 4],
    },
    /// Standard Toon (lilToon core) material (`ComponentKind::LilToonMaterial` / `"lilToon"` · s-1043).
    LilToon(LilToonMaterialView),
}

impl MaterialAssetView {
    /// True iff all material parameters satisfy the [`super::super`] field-spec bounds.
    #[inline]
    pub fn is_valid(self) -> bool {
        match self {
            Self::PbsMetallic {
                shader,
                metallic,
                roughness,
                emissive_rgba,
            } => {
                shader <= 1
                    && metallic.is_finite()
                    && (0.0..=1.0).contains(&metallic)
                    && roughness.is_finite()
                    && (0.04..=1.0).contains(&roughness)
                    && emissive_rgba.iter().all(|&x| x.is_finite() && x >= 0.0)
            }
            Self::LilToon(v) => v.is_valid(),
        }
    }
}

/// Resolved draw binding for an enabled [`super::ComponentRole::Renderer`] component (s-770 / s-1103).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedRendererView {
    pub renderer_id: ComponentId,
    pub mesh_id: ComponentId,
    /// Primary resolved `ComponentRole::Material` ID (first valid entry in
    /// `MESH_RENDERER_MATERIALS`, or legacy `MESH_RENDERER_MATERIAL`).
    pub material_id: ComponentId,
    pub mesh: MeshAssetView,
    pub material: MaterialAssetView,
    /// Per-slot resolved `ComponentRole::Material` IDs for `MESH_RENDERER_MATERIALS (700)`.
    /// Entries `0..material_slot_count` are `Some(cid)` when resolved or `None` when unset/invalid.
    pub material_slots: [Option<ComponentId>; alchemy_protocol::MAX_MESH_MATERIAL_SLOTS],
    /// Declared slot count in `MESH_RENDERER_MATERIALS (700)` (`0..=MAX_MESH_MATERIAL_SLOTS`).
    pub material_slot_count: u8,
}

impl ResolvedRendererView {
    /// Resolve the `ComponentRole::Material` target for submesh slot `slot_idx` (s-1103).
    ///
    /// Returns the slot's resolved `ComponentId` when `slot_idx < material_slot_count` and
    /// that slot resolved validly; otherwise falls back to the primary valid `material_id`
    /// (first valid slot in `MESH_RENDERER_MATERIALS` or valid legacy `MESH_RENDERER_MATERIAL`).
    /// Returns `None` if `material_id == 0`.
    #[inline]
    pub const fn material_ref_for_slot(&self, slot_idx: usize) -> Option<ComponentId> {
        if slot_idx < self.material_slot_count as usize {
            if let Some(cid) = self.material_slots[slot_idx] {
                return Some(cid);
            }
        }
        if self.material_id != 0 {
            Some(self.material_id)
        } else {
            None
        }
    }
}

/// Ring 1 value-type view over any enabled [`super::ComponentRole::PhysicsBody`] component (s-787 / s-789).
///
/// Guarantees:
/// - Fail-closed validation via [`Self::is_valid`] (finite strictly positive `mass`,
///   `gravity_scale ∈ [-10.0, 10.0]`, `linear_damping ∈ [0.0, 1.0]`).
/// - [`Self::inv_mass`] returns `1.0 / mass` only for valid [`RigidBodyMotionType::Dynamic`] bodies,
///   and `0.0` otherwise (`Kinematic`, `Static`, or invalid parameters).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigidBodyView {
    pub motion_type: RigidBodyMotionType,
    pub mass: f32,
    pub gravity_scale: f32,
    pub linear_damping: f32,
}

impl RigidBodyView {
    /// True iff `mass` is finite and strictly positive and `gravity_scale` / `linear_damping`
    /// lie in their valid finite domains.
    #[inline]
    pub fn is_valid(self) -> bool {
        self.mass.is_finite()
            && self.mass > 0.0
            && self.gravity_scale.is_finite()
            && (crate::scene_store::components::physics::RIGID_BODY_GRAVITY_SCALE_MIN
                ..=crate::scene_store::components::physics::RIGID_BODY_GRAVITY_SCALE_MAX)
                .contains(&self.gravity_scale)
            && self.linear_damping.is_finite()
            && (crate::scene_store::components::physics::RIGID_BODY_LINEAR_DAMPING_MIN
                ..=crate::scene_store::components::physics::RIGID_BODY_LINEAR_DAMPING_MAX)
                .contains(&self.linear_damping)
    }

    /// True iff this body participates in dynamic physics integration (`Dynamic` + valid parameters).
    #[inline]
    pub fn is_dynamic(self) -> bool {
        self.motion_type == RigidBodyMotionType::Dynamic && self.is_valid()
    }

    /// Inverse mass for Ring 2 dynamics (`1.0 / mass` for valid `Dynamic`; `0.0` otherwise).
    #[inline]
    pub fn inv_mass(self) -> f64 {
        if self.is_dynamic() {
            let inv = 1.0 / f64::from(self.mass);
            if inv.is_finite() && inv > 0.0 {
                inv
            } else {
                0.0
            }
        } else {
            0.0
        }
    }
}

/// Ring 1 value-type view over a live, enabled [`super::ComponentRole::Shader`] component (s-1041).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShaderAssetView {
    pub mode: ShaderMode,
    pub unpacked: bool,
    pub schema_version: u32,
}

/// Ring 1 value-type view over a live, enabled [`super::ComponentRole::Texture`] component (s-1042).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Texture2DAssetView {
    pub blake3: [u8; 32],
    pub color_space: TextureColorSpace,
    pub wrap_mode: TextureWrapMode,
    pub filter_mode: TextureFilterMode,
}

/// Ring 1 zero-allocation `Copy` view over a live, enabled `AvatarRoot` component (s-1148).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvatarRootView {
    pub blake3: [u8; 32],
    pub eye_height_m: f32,
    pub schema_version: u32,
}

impl AvatarRootView {
    /// True iff `eye_height_m` and `schema_version` satisfy the protocol field bounds.
    #[inline]
    pub fn is_valid(self) -> bool {
        alchemy_protocol::is_valid_avatar_eye_height_m(self.eye_height_m)
            && alchemy_protocol::is_valid_avatar_schema_version(self.schema_version)
    }
}

/// Ring 1 zero-allocation `Copy` view over a live, enabled `AvatarWearer` component (s-1148).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AvatarWearerView {
    pub blake3: [u8; 32],
    pub source_node: crate::scene_store::EntityId,
}
