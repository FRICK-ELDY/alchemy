//! Client-local onboarding 3D space "Alchemy Garden" (`gateway_scene/`, s-981–s-985, s-995).
//!
//! Guarantees:
//! - Renders the minimal pre-room garden (dawn sky, near & far islands, pedestal, broken light
//!   guide, glowing crystal, sequential bridge scaffolds, and far-island beacon) using only
//!   client-bundled simple shapes and colors behind the Desktop Dash menu.
//! - Progressively adds optional scenery (`scenery/`: multi-band dawn sky gradient, distant
//!   floating silhouettes, and instanced dawn particles) via async CPU preparation separated from
//!   bounded chunked GPU uploads, falling back immediately to the minimal static garden on
//!   `lightweight_display`, `reduced_motion`, missing/corrupt assets, room entry, or budget overrun.
//! - Provides reversible crystal-to-pedestal bridge completion and far-beacon illumination across
//!   3 equivalent input paths (drag-to-pedestal, select-then-click pedestal, and keyboard-only
//!   `Tab` / `Enter` / `Space` / `R` / `Backspace`), including instant static completion under
//!   reduced-motion mode (`state.rs`, `interaction.rs`, `pointer.rs`, `hit_test.rs`).
//! - Prioritizes Dash menus, text inputs / IME, modals, and warnings over garden input via
//!   [`GardenInputGate`], releases drags cleanly on mid-drag / out-of-bounds / focus-loss /
//!   boot-restore transitions, and never triggers connection, look-capture, or shared scene edits.
//! - Manages visibility on its own lifecycle (`GardenVisibilityInput` / `should_render_garden`),
//!   separate from shared-world `empty_shell` (x007d): hidden during Join / Host and while in a
//!   room (0 garden draw calls), and restored on Join / Host failure or Leave.
//! - Falls back cleanly to the lightweight clear background + menu when GPU pipeline
//!   initialization fails (`GatewaySceneRenderer`).
//! - Fully isolated from shared `SceneStore`, Zenoh, HTTP, `host-server`, voice, and external
//!   GLB asset fetches (zero network calls, zero shared entities, zero host spawns).
//!
//! Non-guarantees:
//! - Automatic camera movement, forced tutorials, or blocking completion dialogs.
//! - Head-locked garden background motion or automatic VR camera motion.
//! - Real-time backdrop blur or external network asset streaming.
//! - Persisting or synchronizing garden state across rooms or peers.

#![forbid(unsafe_code)]

#[cfg(test)]
mod bridge_tests;
mod camera;
#[cfg(test)]
mod drag_safety_tests;
mod gpu;
mod gpu_xr;
mod handoff;
#[cfg(test)]
mod handoff_tests;
mod hit_test;
mod interaction;
#[cfg(test)]
mod interaction_tests;
mod laser_grab;
#[cfg(test)]
mod laser_grab_tests;
mod lifecycle;
mod locomotion;
#[cfg(test)]
mod locomotion_tests;
mod pointer;
mod renderer;
mod scene;
mod scenery;
mod shaders;
mod state;
#[cfg(test)]
mod tests;
mod xr_interaction;

pub use camera::garden_view_proj_for_camera;
#[cfg(all(test, feature = "headless-gpu-tests"))]
pub use handoff::{GardenGeneration, GardenLifecyclePhase};
pub use handoff::{GardenHandoffController, GardenHandoffEffect, GardenHandoffEvent};
pub use interaction::GardenInteractionState;
pub use laser_grab::{GardenLaserFeedback, GardenLaserGrabController, GARDEN_LASER_MAX_DISTANCE};
pub use lifecycle::{GardenFrameInput, GardenRenderOutcome, GardenVisibilityInput};
pub use locomotion::{GardenCameraSpec, GardenLocomotionState, GardenMoveKeys};
pub use renderer::GatewaySceneRenderer;
pub use scene::garden_focus_ndc_offset;
#[cfg(test)]
pub use scene::{
    crystal_object_for_state, fill_garden_objects, pedestal_object, CRYSTAL_IDLE_POS,
    MAX_GARDEN_OBJECTS, PEDESTAL_POS,
};
#[cfg(test)]
pub use scenery::{
    evaluate_scenery_budget, BudgetVerdict, GardenPerfBudget, GardenPerfPhase, GardenPerfSample,
    GardenSceneryMode,
};
pub use scenery::{GardenQualityPrefs, GardenSceneryController, GardenSceneryFrame};
pub use state::{
    GardenInputGate, GardenInteractiveRegion, GardenKey, GardenKeyOutcome, GardenPointerOutcome,
};
#[cfg(test)]
pub use state::{GardenTouchPhase, GardenVisualState};
#[cfg(test)]
pub use xr_interaction::{
    garden_point_to_stage, xr_garden_eye_view_proj, xr_garden_stage_transform,
};
pub use xr_interaction::{
    XrGardenCursorKind, XrGardenHandInput, XrGardenInputController, XrGardenStepInput,
    XrGardenStepOutput,
};

#[cfg(test)]
pub(crate) fn crystal_screen_center_for_test(
    region: GardenInteractiveRegion,
    state: &GardenInteractionState,
) -> Option<[f32; 2]> {
    let obj = scene::crystal_object_for_state(state.visual_state());
    hit_test::project_garden_world_to_screen(region, glam::Vec3::from_array(obj.position))
}
