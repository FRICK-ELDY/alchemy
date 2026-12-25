//! Value-type component roles and asset views (DoD / non-trait-object · s-770 / s-1103).
//!
//! Guarantees:
//! - Non-leaf wiring module only (no implementation bodies; no glob re-exports).
//! - Every registered [`super::catalog::ComponentKind`] maps to exactly one [`ComponentRole`].
//! - [`MeshAssetView`], [`ColliderAssetView`], [`MaterialAssetView`], [`ResolvedRendererView`],
//!   [`RigidBodyView`], [`ShaderAssetView`], and [`Texture2DAssetView`] provide zero-allocation
//!   `Copy` value-type projections over Ring 1 components.
//!
//! Non-guarantees:
//! - Dynamic plugin roles, trait-object component dispatch, or `BakeMesh`.

mod geometry;
mod render_physics;

pub use geometry::{ColliderAssetView, ComponentRole, MeshAssetView};
pub use render_physics::{
    AvatarRootView, AvatarWearerView, MaterialAssetView, ResolvedRendererView, RigidBodyView,
    ShaderAssetView, Texture2DAssetView,
};
