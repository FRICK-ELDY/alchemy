//! Value-type component roles and asset views (DoD / non-trait-object · s-770).
//!
//! Guarantees:
//! - Every registered [`super::catalog::ComponentKind`] maps to exactly one [`ComponentRole`].
//! - [`MeshAssetView`], [`ColliderAssetView`], [`MaterialAssetView`], [`ResolvedRendererView`],
//!   and [`RigidBodyView`] provide zero-allocation value-type projections over Ring 1 components
//!   so rendering, physics, and `SimArena` projection depend on roles rather than concrete kinds
//!   like `BoxMesh`/`BoxCollider`.
//! - [`ColliderAssetView`] stays distinct from [`crate::tape::ColliderShape`] (`#[repr(C, align(16))]`
//!   Pod Ring 2 layout) and fails closed on non-finite / non-positive extents when converting via
//!   [`ColliderAssetView::to_tape_collider_shape`] / `From<ColliderAssetView> for ColliderShape`.
//!
//! Non-guarantees:
//! - Dynamic plugin roles, trait-object component dispatch, multi-Material lists, or `BakeMesh`.

use super::assets::{
    cone_preset_index_for_sides, sphere_preset_index_for_segments, LilToonMaterialView, ShaderMode,
    TextureColorSpace, TextureFilterMode, TextureWrapMode,
};
use super::physics::RigidBodyMotionType;
use crate::scene_store::ComponentId;
use crate::tape::ColliderShape;

/// Functional role of a Ring 1 component kind (s-770).
///
/// Used for fail-closed `ComponentRef` resolution, Inspector candidate filtering,
/// and shape/renderer/physics projection without hardcoding concrete kinds.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComponentRole {
    /// Procedural or asset mesh provider (e.g. `BoxMesh`, future `SphereMesh`).
    Mesh = 1,
    /// Surface shading material provider (e.g. `Material` / `PBS Metallic`).
    Material = 2,
    /// Draw binding linking a Mesh and Material (e.g. `MeshRenderer`).
    Renderer = 3,
    /// Collision geometry provider (e.g. `BoxCollider`, future `SphereCollider`).
    Collider = 4,
    /// Grab / interaction capability provider (e.g. `Grabbable`).
    Grab = 5,
    /// Scene lighting source (e.g. `Light`).
    Light = 6,
    /// Reactive Dual-AST logic node (e.g. `Logic`).
    Logic = 7,
    /// Structural / scope marker (e.g. `ObjectRoot`).
    Marker = 8,
    /// World-space component-driven UI element or canvas (e.g. `Canvas`, `Text`, `Button`).
    Ui = 9,
    /// Physics dynamics body provider (e.g. `RigidBody` · s-787).
    PhysicsBody = 10,
    /// Shader asset provider (e.g. `ShaderRoot` · s-1041).
    Shader = 11,
    /// Texture asset provider (e.g. `Texture2D` · s-1042).
    Texture = 12,
}

impl ComponentRole {
    /// Total number of defined [`ComponentRole`] variants.
    pub const COUNT: usize = 12;

    /// All defined roles in deterministic order.
    pub const ALL: &'static [ComponentRole] = &[
        Self::Mesh,
        Self::Material,
        Self::Renderer,
        Self::Collider,
        Self::Grab,
        Self::Light,
        Self::Logic,
        Self::Marker,
        Self::Ui,
        Self::PhysicsBody,
        Self::Shader,
        Self::Texture,
    ];

    /// Dense 0-based index (`0..Self::COUNT`), exhaustively covering every variant.
    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Mesh => 0,
            Self::Material => 1,
            Self::Renderer => 2,
            Self::Collider => 3,
            Self::Grab => 4,
            Self::Light => 5,
            Self::Logic => 6,
            Self::Marker => 7,
            Self::Ui => 8,
            Self::PhysicsBody => 9,
            Self::Shader => 10,
            Self::Texture => 11,
        }
    }

    /// True for spatial object-authoring roles that supersede legacy node `FLAGS` Grab
    /// (`Mesh` / `Material` / `Renderer` / `Collider` / `Grab` / `Marker` / `PhysicsBody`;
    /// s-737 / s-770 / s-787).
    #[inline]
    pub const fn is_spatial_authoring(self) -> bool {
        matches!(
            self,
            Self::Mesh
                | Self::Material
                | Self::Renderer
                | Self::Collider
                | Self::Grab
                | Self::Marker
                | Self::PhysicsBody
        )
    }
}

// Compile-time exhaustiveness guard: adding a new `ComponentRole` variant forces updating
// `ComponentRole::index` (exhaustive match), `ComponentRole::COUNT`, and `ComponentRole::ALL`.
const _: () = {
    assert!(ComponentRole::ALL.len() == ComponentRole::COUNT);
    let mut seen = [false; ComponentRole::COUNT];
    let mut i = 0;
    while i < ComponentRole::ALL.len() {
        let idx = ComponentRole::ALL[i].index();
        assert!(idx < ComponentRole::COUNT);
        assert!(!seen[idx], "duplicate entry in ComponentRole::ALL");
        seen[idx] = true;
        i += 1;
    }
    let mut j = 0;
    while j < ComponentRole::COUNT {
        assert!(seen[j], "missing variant in ComponentRole::ALL");
        j += 1;
    }
};

#[inline]
fn all_finite_positive_3(v: [f32; 3]) -> bool {
    v[0].is_finite()
        && v[0] > 0.0
        && v[1].is_finite()
        && v[1] > 0.0
        && v[2].is_finite()
        && v[2] > 0.0
}

#[inline]
fn all_finite_3(v: [f32; 3]) -> bool {
    v[0].is_finite() && v[1].is_finite() && v[2].is_finite()
}

/// Ring 1 value-type view over any enabled [`ComponentRole::Mesh`] component (s-770 / s-772 / s-812 / s-814).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MeshAssetView {
    /// Axis-aligned procedural box (`BoxMesh`).
    Box {
        half_extents: [f32; 3],
        uv_scale: [f32; 3],
    },
    /// Procedural UV sphere (`SphereMesh`; `segments` is the canonical longitude count).
    Sphere { radius: f32, segments: u32 },
    /// Procedural XZ plane quad (`QuadMesh`; full `width` along X and `depth` along Z).
    Quad { width: f32, depth: f32 },
    /// Content-addressed static mesh (`StaticMesh`; 32-byte BLAKE3 digest decoded from `alch://` URI).
    Static { blake3: [u8; 32] },
    /// Procedural right circular cone (`ConeMesh`; apex `+Y` / base `-Y` centered on local origin).
    Cone {
        radius: f32,
        height: f32,
        sides: u32,
    },
}

impl MeshAssetView {
    /// True iff all geometric parameters are finite, strictly positive, and within supported bounds.
    #[inline]
    pub fn is_valid(self) -> bool {
        match self {
            Self::Box {
                half_extents,
                uv_scale,
            } => all_finite_positive_3(half_extents) && all_finite_positive_3(uv_scale),
            Self::Sphere { radius, segments } => {
                radius.is_finite()
                    && radius > 0.0
                    && sphere_preset_index_for_segments(segments).is_some()
            }
            Self::Quad { width, depth } => {
                width.is_finite() && width > 0.0 && depth.is_finite() && depth > 0.0
            }
            Self::Static { .. } => true,
            Self::Cone {
                radius,
                height,
                sides,
            } => {
                radius.is_finite()
                    && radius > 0.0
                    && height.is_finite()
                    && height > 0.0
                    && cone_preset_index_for_sides(sides).is_some()
            }
        }
    }

    /// Local axis-aligned bounding half-extents `[hx, hy, hz]`.
    #[inline]
    pub const fn bounding_half_extents(self) -> [f32; 3] {
        match self {
            Self::Box { half_extents, .. } => half_extents,
            Self::Sphere { radius, .. } => [radius, radius, radius],
            Self::Quad { width, depth } => [width * 0.5, 0.0, depth * 0.5],
            Self::Static { .. } => [0.5, 0.5, 0.5],
            Self::Cone { radius, height, .. } => [radius, height * 0.5, radius],
        }
    }

    /// Uniform bounding half-extent (max axis) for legacy uniform cuboid mirrors.
    ///
    /// Fails closed to `0.0` when any geometric parameter is non-finite or `<= 0.0`
    /// (prevents IEEE `f32::max` from hiding a `NaN` or negative axis behind a positive sibling).
    #[inline]
    pub fn uniform_half_extent(self) -> f32 {
        if !self.is_valid() {
            return 0.0;
        }
        let he = self.bounding_half_extents();
        he[0].max(he[1]).max(he[2])
    }

    /// Optional corner radius for rounded bounds projection (`0.0` for sharp boxes/quads/cones/static meshes, `radius` for spheres).
    #[inline]
    pub const fn corner_radius(self) -> f32 {
        match self {
            Self::Box { .. } | Self::Quad { .. } | Self::Static { .. } | Self::Cone { .. } => 0.0,
            Self::Sphere { radius, .. } => radius,
        }
    }
}

/// Ring 1 value-type view over any enabled [`ComponentRole::Collider`] component (s-770 / s-772 / s-883 / s-926).
///
/// Intentionally distinct from [`ColliderShape`] (`#[repr(C, align(16))]` Pod Ring 2 tape).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColliderAssetView {
    /// Axis-aligned box collider (`BoxCollider`) with local half-extents and center offset.
    Box {
        half_extents: [f32; 3],
        offset: [f32; 3],
    },
    /// Sphere collider (`SphereCollider`).
    Sphere { radius: f32 },
    /// Right circular cone collider (`ConeCollider`; apex `+Y` / base `-Y` + local center offset).
    Cone {
        radius: f32,
        height: f32,
        offset: [f32; 3],
    },
}

impl ColliderAssetView {
    /// True iff all collider extents are finite and strictly positive and any local offset is finite.
    #[inline]
    pub fn is_valid(self) -> bool {
        match self {
            Self::Box {
                half_extents,
                offset,
            } => all_finite_positive_3(half_extents) && all_finite_3(offset),
            Self::Sphere { radius } => radius.is_finite() && radius > 0.0,
            Self::Cone {
                radius,
                height,
                offset,
            } => {
                radius.is_finite()
                    && radius > 0.0
                    && height.is_finite()
                    && height > 0.0
                    && all_finite_3(offset)
            }
        }
    }

    /// Local axis-aligned bounding half-extents `[hx, hy, hz]`.
    #[inline]
    pub const fn bounding_half_extents(self) -> [f32; 3] {
        match self {
            Self::Box { half_extents, .. } => half_extents,
            Self::Sphere { radius } => [radius, radius, radius],
            Self::Cone { radius, height, .. } => [radius, height * 0.5, radius],
        }
    }

    /// Local center offset `[ox, oy, oz]` in meters (`[0, 0, 0]` for spheres).
    #[inline]
    pub const fn local_offset(self) -> [f32; 3] {
        match self {
            Self::Box { offset, .. } | Self::Cone { offset, .. } => offset,
            Self::Sphere { .. } => [0.0, 0.0, 0.0],
        }
    }

    /// Uniform bounding half-extent (max axis) for legacy uniform host `CuboidBoxes`.
    ///
    /// Fails closed to `0.0` when any axis is non-finite or `<= 0.0` (or offset is non-finite).
    #[inline]
    pub fn uniform_half_extent(self) -> f32 {
        if !self.is_valid() {
            return 0.0;
        }
        let he = self.bounding_half_extents();
        he[0].max(he[1]).max(he[2])
    }

    /// Optional corner radius for rounded bounds projection (`0.0` for sharp boxes/cones, `radius` for spheres).
    #[inline]
    pub const fn corner_radius(self) -> f32 {
        match self {
            Self::Box { .. } | Self::Cone { .. } => 0.0,
            Self::Sphere { radius } => radius,
        }
    }

    /// Convert into Ring 2 [`ColliderShape`] preserving exact local extents and offset.
    ///
    /// Fails closed to [`ColliderShape::default`] (`NONE`) when [`Self::is_valid`] is false.
    #[inline]
    pub fn to_tape_collider_shape(self) -> ColliderShape {
        if !self.is_valid() {
            return ColliderShape::default();
        }
        match self {
            Self::Box {
                half_extents,
                offset,
            } => ColliderShape::box_shape(half_extents, offset),
            Self::Sphere { radius } => ColliderShape::sphere(radius),
            Self::Cone {
                radius,
                height,
                offset,
            } => ColliderShape::cone(radius, height, offset),
        }
    }

    /// Convert into Ring 2 [`ColliderShape`] using the uniform max-axis mirror.
    ///
    /// Retained for backward compatibility with callers expecting uniform cubes (e.g. legacy
    /// tests/tools); production host projection uses [`Self::to_tape_collider_shape`] (s-883)
    /// to preserve anisotropic `half_extents` and `offset`.
    ///
    /// Fails closed to [`ColliderShape::default`] (`NONE`) when [`Self::is_valid`] is false.
    #[inline]
    pub fn to_uniform_tape_collider_shape(self) -> ColliderShape {
        if !self.is_valid() {
            return ColliderShape::default();
        }
        match self {
            Self::Box { offset, .. } => {
                let he = self.uniform_half_extent();
                ColliderShape::box_shape([he, he, he], offset)
            }
            Self::Sphere { radius } => ColliderShape::sphere(radius),
            Self::Cone {
                radius,
                height,
                offset,
            } => ColliderShape::cone(radius, height, offset),
        }
    }
}

impl From<ColliderAssetView> for ColliderShape {
    #[inline]
    fn from(view: ColliderAssetView) -> Self {
        view.to_tape_collider_shape()
    }
}

/// Ring 1 value-type view over any enabled [`ComponentRole::Material`] component (s-770 / s-1043).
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
    /// True iff all material parameters satisfy the [`super::super::components`] field-spec bounds.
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

/// Resolved draw binding for an enabled [`ComponentRole::Renderer`] component (s-770).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedRendererView {
    pub renderer_id: ComponentId,
    pub mesh_id: ComponentId,
    pub material_id: ComponentId,
    pub mesh: MeshAssetView,
    pub material: MaterialAssetView,
}

/// Ring 1 value-type view over any enabled [`ComponentRole::PhysicsBody`] component (s-787 / s-789).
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

/// Ring 1 value-type view over a live, enabled [`ComponentRole::Shader`] component (s-1041).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShaderAssetView {
    pub mode: ShaderMode,
    pub unpacked: bool,
    pub schema_version: u32,
}

/// Ring 1 value-type view over a live, enabled [`ComponentRole::Texture`] component (s-1042).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Texture2DAssetView {
    pub blake3: [u8; 32],
    pub color_space: TextureColorSpace,
    pub wrap_mode: TextureWrapMode,
    pub filter_mode: TextureFilterMode,
}
