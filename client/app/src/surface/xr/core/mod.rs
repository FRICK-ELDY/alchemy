//! Backend-agnostic XR frame logic (x0120).
//!
//! Guarantees: one-frame Dash / Context / laser smooth / Grab / Intent / turn
//! from [`super::sample::XrInputSample`]; OpenXR types never appear here; empty path matches
//! current session (`!vr_active` yield clears Intent; `!should_render` only
//! advances laser empty streak + dash push).
//! Non-guarantees: GPU draw; OpenXR session lifecycle; emulator I/O (→ x0121).
//!
//! ## Submodules
//!
//! - `laser`: per-session XR laser smoothing, UI stickiness, and active laser hand selection
//! - `grab_scale`: world Grab state, bimanual item/user scale math, and grip hysteresis
//! - `frame`: `XrFrameCore` per-frame execution
//! - `ui_sync`: XR SystemUi peer request enqueueing and hotswitch UI sync

mod frame;
mod grab_scale;
mod laser;
mod ui_sync;

#[cfg(test)]
mod garden_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod viewport_tests;

pub(super) use grab_scale::HeldGrabState;
pub use laser::XrLaserHands;

use std::time::{Duration, Instant};

use glam::{Mat4, Quat, Vec3};

use super::wgpu_overlays::{LaserBeamDraw, LASER_BEAM_SLOTS};
use crate::context_radial::{ContextRadialState, ContextRadialUix, HandSide};
use crate::spatial_lens::SpatialLensController;
use crate::system_ui::dash_panel::{DashPanelPack, XrDashViewport};
use crate::system_ui::paint::AdaptedLayout;
use crate::system_ui::SystemUi;
use crate::virtual_keyboard::VirtualKeyboardState;

use grab_scale::hand_index;

pub const UI_CANVAS_W: u32 = 960;
pub const UI_CANVAS_H: u32 = 540;
/// Context Save peer wait: Desktop stalled / unresponsive → fail-closed (x00ce).
const CONTEXT_SAVE_TIMEOUT: Duration = Duration::from_secs(15);
/// Primary trigger click threshold (Dash / Context Radial UI click).
pub const PRIMARY_TRIGGER_THRESHOLD: f32 = 0.7;
/// Controller grip press threshold for world Grab rising edge (#560).
pub const GRAB_PRESS_THRESHOLD: f32 = 0.5;
/// Controller grip release threshold (hysteresis below `GRAB_PRESS_THRESHOLD`; #560).
pub const GRAB_RELEASE_THRESHOLD: f32 = 0.3;
/// Consecutive `!should_render` empties before clearing laser had-tracking (x00f5).
const LASER_EMPTY_SNAP_FRAMES: u32 = 3;
const CONTEXT_AIM_PENDING_FRAMES: u32 = 12;

#[derive(Clone, Debug)]
pub struct XrFrameDraw {
    pub floor_model: Mat4,
    pub highlight: Option<u32>,
    /// Densely packed stage-space lasers (not hand-indexed; ≤ [`LASER_BEAM_SLOTS`]).
    /// Primary trigger on each hand · Grab/Lens exceptions.
    pub laser_beams: [Option<LaserBeamDraw>; LASER_BEAM_SLOTS],
    /// Optional 3D Direct-Manipulation Gizmo mesh in world space (S14 · `Arc` zero-copy share).
    pub gizmo_mesh: Option<std::sync::Arc<alchemy_client_core::gizmo::GizmoMeshData>>,
    pub draw_ui_panels: bool,
    /// Client-local onboarding garden stereo frame state (s-995).
    pub garden_frame: crate::gateway_scene::GardenFrameInput,
    /// Display preferences governing optional XR garden scenery (s-995).
    pub garden_quality_prefs: crate::gateway_scene::GardenQualityPrefs,
    #[allow(dead_code)] // Reserved for post-present click timing experiments / emu HUD.
    pub head: (Vec3, Quat),
    #[allow(dead_code)]
    pub smooth_aim: Option<(Vec3, Quat)>,
}

/// One XR session's backend-agnostic frame logic.
pub struct XrFrameCore {
    pub ui: SystemUi,
    /// Single physical-dimensions-based XR Dash viewport shared by layout, draw, and ray hit (s-994).
    pub dash_viewport: XrDashViewport,
    pub dash_pack: DashPanelPack,
    nameplate_cache: crate::nameplate::NameplateCache,
    world_ui: crate::world_ui::UixEngine,
    world_ui_hover: crate::world_ui::WorldUiHoverState,
    world_ui_volatile: crate::world_ui::WorldUiVolatileState,
    pub ui_upload_headers: Vec<crate::spatial_lens::GpuPanelHeader>,
    pub ui_upload_prims: Vec<crate::spatial_lens::GpuUiPrim>,
    menu_was_down: bool,
    select_was_down: bool,
    context_was_down_l: bool,
    context_was_down_r: bool,
    context_radial: ContextRadialState,
    context_uix: ContextRadialUix,
    context_sync: crate::context_radial::ContextRadialSyncTracker,
    context_board: Option<(Vec3, Quat)>,
    context_leave_miss: u32,
    context_pending_anchor: Option<(HandSide, u32)>,
    context_save_pending: bool,
    context_save_correlation: Option<u64>,
    context_save_corr_seq: u64,
    context_save_owner: Option<HandSide>,
    context_save_started_at: Option<Instant>,
    held_grab: Option<HeldGrabState>,
    /// Hand currently holding a Spatial Lens local reference grab token (s-905).
    ref_grab_hand: Option<HandSide>,
    /// Spatial Formula node editor local interaction state (s-914).
    pub dual_editor: crate::dual_editor::DualEditorInteraction,
    /// Shared spatial `NodeBrowser` panel controller (s-1059).
    pub node_browser: crate::node_browser::NodeBrowserController,
    dual_editor_trigger_was_down: [bool; 2],
    /// Per-hand controller grip hysteresis state `[left, right]` (#560).
    grip_held: [bool; 2],
    /// Independent Left / Right hand Common Tools equip state (s-936).
    tools: crate::tools::PerHandToolEquipState,
    /// Per-hand primary trigger edge state for XR Common Tool tip selection `[left, right]` (s-936).
    tool_trigger_was_down: [bool; 2],
    /// Last observed room ID for clearing per-hand tool state on room switch (s-936).
    last_room_id: String,
    /// Previous `room_save_live` flag for clearing per-hand tool state on room leave (s-936).
    was_room_save_live: bool,
    view_yaw: f32,
    snap_armed: bool,
    was_vr_active: bool,
    laser: XrLaserHands,
    logged_box_count: Option<usize>,
    /// Hotswitch resume: snap laser on the next rendered frame (not empty).
    pending_resume_snap: bool,
    /// Device-agnostic Personal Spatial Lens controller (S10 · shared API with Desktop).
    pub lens: SpatialLensController,
    /// Head-locked Virtual Keyboard used while editing an entity Name in XR Spatial Lens (S10).
    lens_keyboard: VirtualKeyboardState,
    lens_keyboard_view: AdaptedLayout,
    lens_kb_primary_was_down: bool,
    /// True when the active hand ray hit the XR Lens Virtual Keyboard on the previous frame (blocks world Grab).
    lens_kb_hit_active: bool,
    /// Monotonic request ID for XR Formula / Shader two-phase Apply publish handoffs (s-1113).
    xr_text_apply_seq: u64,
    /// Last observed `avatar_rig_clear_epoch` for clearing pending XR Apply state across host resets (s-1113).
    last_xr_apply_clear_epoch: u64,
    /// Pending XR Formula text Apply requests awaiting Zenoh publish results `(request_id, root_entity_id, phase_a_plan)` (s-1113).
    pending_formula_publish: Vec<(u64, u32, Option<Box<alchemy_shared_sim::FormulaDiffPlan>>)>,
    /// Pending XR Shader text Apply requests awaiting Zenoh publish results `(request_id, root_entity_id, phase_a_plan)` (s-1113).
    pending_shader_publish: Vec<(u64, u32, Option<Box<alchemy_shared_sim::ShaderDiffPlan>>)>,
    /// Bounded lazy catalog thumbnail cache wired to XR `SpatialLensGpu` thumbnail atlas (s-1113).
    pub(crate) catalog_thumbnails: crate::system_ui::catalog_thumbnails::CatalogThumbnailCache,
    /// Last `(logged_in_user, assets_url, world_url)` scope for XR thumbnail boundary clear (s-1113).
    last_thumb_scope: Option<(String, String, String)>,
    /// Throttle XR world-grab bimanual Scale scrub puts (same floor as Gizmo · s-697).
    last_grab_scale_scrub: Option<Instant>,
    /// Empty-hand user scale: hand distance when gesture began (s-698).
    user_scale_start_dist: Option<f32>,
    /// UserRoot uniform at user-scale gesture begin (s-698).
    user_scale_base: f32,
    /// Client-local onboarding garden interaction state (s-995; non-persistent, isolated from SceneStore).
    garden: crate::gateway_scene::GardenInteractionState,
    /// Single lifecycle & handoff controller for XR garden input/render/transient resources (s-995).
    pub(crate) garden_handoff: crate::gateway_scene::GardenHandoffController,
    /// Optional progressive garden scenery controller (s-985 / s-995).
    pub(crate) garden_scenery: crate::gateway_scene::GardenSceneryController,
    /// Per-hand XR ray interaction state for the onboarding garden (s-995).
    xr_garden_input: crate::gateway_scene::XrGardenInputController,
    /// Pending GPU transient-resource release flag consumed by `wgpu_session::render`.
    garden_gpu_release_pending: bool,
    /// Pending GPU permanent shutdown flag consumed by `wgpu_session::render`.
    garden_gpu_shutdown_pending: bool,
    /// Set when Exit UiAction fires; outer session should request_exit.
    pub exit_requested: bool,
}
