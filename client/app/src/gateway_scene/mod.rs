//! Client-local onboarding 3D space "Alchemy Garden" (`gateway_scene/`, s-981).
//!
//! Guarantees:
//! - Renders the minimal pre-room garden (dawn sky, near & far islands, pedestal, broken light
//!   guide, and glowing crystal) using only client-bundled simple shapes and colors behind the
//!   Desktop Dash menu.
//! - Manages visibility on its own lifecycle (`GardenVisibilityInput` / `should_render_garden`),
//!   separate from shared-world `empty_shell` (x007d): hidden during Join / Host and while in a
//!   room (0 garden draw calls), and restored on Join / Host failure or Leave.
//! - Falls back cleanly to the lightweight clear background + menu when GPU pipeline
//!   initialization fails (`GatewaySceneRenderer`).
//! - Fully isolated from shared `SceneStore`, Zenoh, HTTP, `host-server`, voice, and external
//!   GLB asset fetches (zero network calls, zero shared entities, zero host spawns).
//!
//! Non-guarantees:
//! - Crystal touch, hover, or bridge interaction (s-982 / s-983).
//! - Distant scenery, particles, or optional high-cost decorations (s-985).
//! - OpenXR stereo garden rendering (s-995).

#![forbid(unsafe_code)]

mod gpu;
mod lifecycle;
mod scene;
mod shaders;
#[cfg(test)]
mod tests;

pub use gpu::GatewaySceneRenderer;
pub use lifecycle::{GardenFrameInput, GardenRenderOutcome, GardenVisibilityInput};
pub use scene::garden_focus_ndc_offset;
