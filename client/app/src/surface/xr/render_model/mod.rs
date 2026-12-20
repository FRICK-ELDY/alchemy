//! XR_EXT_render_model + XR_EXT_interaction_render_model (x000b / x000c / x000d).
//!
//! Guarantees: optional enable; enumerate after sync_actions; GLB bytes + Space per model;
//! textured rig (baseColor when present); per-frame animatable node pose/visibility.
//! Non-guarantees: PBR maps, SteamVR disk paths, every runtime, skins/morphs.
//!
//! Refresh is throttled and incremental so SteamVR change events cannot rebuild
//! controllers / GPU meshes every frame (that froze the app).
//!
//! # Safety (FFI)
//! OpenXR render-model handles are created only after the EXT is enabled on `session`.
//! Every `create_*` error/early-return path destroys the handle; `Drop` / refresh tear-down
//! destroy surviving ones. Buffer sizes follow the OpenXR two-call idiom.

mod cache;
mod ffi;

pub use cache::{enable_if_available, RenderModelCache};
#[allow(unused_imports)]
// Re-exported as part of `enable_if_available` / `RenderModelCache` public signature.
pub use cache::{ControllerModel, RenderModelExtSupport};
