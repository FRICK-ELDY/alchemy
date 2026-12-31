//! Desktop winit + wgpu surface (ESC dash + Noclip + mouse look + Grab).
//!
//! Guarantees: Dash as **screen-space** SpatialLensGpu panel (x00fa F3); Context as
//! world board; cursor → panel UV (Dash = screen rect divide; Context = ray) →
//! system_ui `on_pointer` / click; winit IME Preedit/Commit receive hook;
//! dash-closed LMB → cursor grab (`Confined` then `Locked`); mouse Δ → client-local
//! `CameraLook`; WASD along look (W/S include pitch, A/D horizontal; s-694);
//! Shift sprints (×2), Z toggles half-speed (×½ after sprint); F5 toggles render POV
//! (first ↔ third person offset · s-700; Grab/WASD stay on display eye); look-capture +
//! aim-down then RMB hold → Grab via look-forward ray (x0013 / #307 / #562 / s-695); wheel
//! adjusts distance, Shift+wheel uniform Scale (s-696); Ctrl+wheel self Scale (s-699); `E` +
//! mouse rotates held object. Floor boxes need pitch down.
//! Look yaw/pitch stay client-local (never on Zenoh); Desktop maps them into world
//! `aim_*` so held objects follow gaze like XR controller aim.
//! Auth login/register/logout and room start/join HTTP run on a worker thread; the UI
//! thread only polls the outcome (x002e / P3-9 / x0037).
//! x0053 Companion: F8 toggles VR↔Desktop present; Intent/Grab only while
//! `DesktopRole::owns_input`; present handoff zeros shared `MoveIntent`;
//! exit mirrors XR `presentation.exit_requested`. Zenoh Session ownership stays on
//! Desktop (XR uses presentation flags); bind / leave / mTLS reopen / operator
//! endpoint retarget run in `session_flow` (x00d0). Companion still redraws while
//! `vr_active` (best-effort mirror — extra GPU cost, not a hotswitch guarantee).
//!
//! Session-enter overlay + deferred `bind_room_after_join` (Binding progress) are
//! **Desktop-only**; XR companion does not mirror that wait UX (non-guarantee).
//!
//! Layout (x00d0 / x011a): `mod.rs` = wiring + shared `App` state, `gpu` = wgpu surface /
//! overlay pipelines, `app_frame` = per-frame update / render / Spatial Lens, `grab_laser` =
//! Grab / wheel-scale / laser math, `winit_handler` = `ApplicationHandler` + `handle_ui_action`,
//! `run` = event-loop entrypoint. `support` = leaf helpers (no flow deps), `job` =
//! worker epoch plumbing, `session_flow` = auth / session / Worlds / host,
//! `inventory_flow` = Inventory / Room Save, `hotswitch_flow` = x0053 Dash mirror + XR
//! leave / exit, `ime_flow` = IME allow / XR inject poll / snapshot publish.
//!
//! Linux/WSL: prefer Confined + `CursorMoved` (recenter). `Locked` often succeeds but
//! yields no `DeviceEvent::MouseMotion`, so look appears dead.

#[cfg(feature = "ai-experimental")]
mod ai_flow;
mod app_frame;
mod gpu;
mod grab_laser;
mod hotswitch_flow;
mod hud_help;
mod hud_toast;
#[cfg(windows)]
mod ime_bridge_win;
mod ime_flow;
mod inventory_flow;
mod job;
mod locomotion;
mod run;
mod session_flow;
mod support;
#[cfg(test)]
mod tests;
mod tos_flow;
mod winit_handler;

pub use run::run;

use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use winit::keyboard::{KeyCode, ModifiersState};
use winit::window::{CustomCursor, Window};

use crate::context_radial::{ContextRadialState, ContextRadialUix};
use crate::mesh::CpuMesh;
use crate::scene::{DesktopPov, SharedState};
use crate::spatial_lens::SpatialLensController;
use crate::surface::hotswitch::DesktopRole;
use crate::system_ui::dash_panel::{DashPanelPack, DesktopViewportController};
use crate::system_ui::SystemUi;

use gpu::DesktopGpu;
use grab_laser::DesktopHeldGrab;
use job::AuthJobOutcome;
use session_flow::{PendingRoomBind, SessionAsync, WaitingSessionSnapshot};

/// Radians per pixel (fixed; Settings Facet deferred).
const LOOK_SENSITIVITY: f32 = 0.0025;
/// Match `SceneGpu::desktop_view_proj` pitch clamp (~±88°).
const PITCH_LIMIT: f32 = 1.54;
/// Minimum Desktop Grab distance from eye (meters; #562).
const DESKTOP_MIN_GRAB_DISTANCE: f32 = 0.25;
/// Exponential distance multiplier per mouse wheel notch (`exp(0.15) ≈ 1.16x`; #562).
const DESKTOP_GRAB_SCROLL_LOG_STEP: f32 = 0.15;
/// Exponential uniform Scale multiplier per wheel notch while Shift is held (s-696).
const DESKTOP_GRAB_SCALE_SCROLL_LOG_STEP: f32 = 0.15;
/// Exponential self Scale multiplier per wheel notch while Ctrl is held (s-699).
const DESKTOP_USER_SCALE_SCROLL_LOG_STEP: f32 = 0.15;
/// Object rotation sensitivity (radians per pixel) for `E` + mouse while grabbing (#562).
const DESKTOP_GRAB_ROT_SENS: f32 = 0.005;

struct App {
    mesh: CpuMesh,
    shared: Arc<SharedState>,
    window: Option<Arc<Window>>,
    gpu: Option<DesktopGpu>,
    ui: SystemUi,
    zenoh: Option<zenoh::Session>,
    role: DesktopRole,
    #[cfg(feature = "xr-emulator")]
    emu: Option<Arc<crate::surface::xr_emu::EmuShared>>,
    cursor: (f64, f64),
    primary_down: bool,
    keys_down: HashSet<KeyCode>,
    /// Latest `ModifiersChanged` (Ctrl/Cmd+A and shortcut gating · #362).
    modifiers: ModifiersState,
    /// Z-edge toggle: Intent speed ×½ after Shift sprint (s-694).
    half_speed: bool,
    /// F5-edge Desktop render POV (s-700). Grab / WASD stay first-person eye.
    desktop_pov: DesktopPov,
    /// True while cursor grab is active.
    look_captured: bool,
    /// Once raw device motion arrives, skip CursorMoved look (avoid double sensitivity).
    device_look_active: bool,
    /// CursorMoved Δ accumulated this frame; flushed only if DeviceEvent never arrives (#327).
    pending_cursor_look: (f64, f64),
    /// Ignore one CursorMoved after warping to window center.
    skip_cursor_warp: bool,
    last_cursor: Option<(f64, f64)>,
    /// 1×1 transparent cursor (WSL often ignores `set_cursor_visible(false)` alone).
    blank_cursor: Option<CustomCursor>,
    /// Desktop Grab hold (entity + look-local attach; cleared on release / dash).
    held_grab: Option<DesktopHeldGrab>,
    /// After host reject: block new Grab until the grab button is fully released.
    grab_needs_release: bool,
    /// RMB held (world Grab · s-695; LMB is look-capture / UI / Lens only).
    grab_down: bool,
    /// Resonite-style Context radial (x00ce / s-870 / s-888); shared SceneStore + local fallback.
    context_radial: ContextRadialState,
    context_uix: ContextRadialUix,
    context_sync: crate::context_radial::ContextRadialSyncTracker,
    /// Frozen world board while Context is open (same contract as XR).
    context_board: Option<(glam::Vec3, glam::Quat)>,
    /// Last board-UV from Inside/Edge (scratch; SoT is `context_radial.pointer`).
    context_pointer: (f32, f32),
    /// Consecutive Redraw frames with board-ray Miss (leave-close · x00f8 S3).
    context_leave_miss: u32,
    /// Scratch pack for Dash / Context → SpatialLensGpu.
    dash_pack: DashPanelPack,
    /// Dirty-gated world-space component UIX cache (`Canvas` / `Button` / `Checkbox` / `Slider` / `ScrollRect`).
    world_ui: crate::world_ui::UixEngine,
    /// Current desktop pointer hover/press state for world-space UIX widgets.
    world_ui_hover: crate::world_ui::WorldUiHoverState,
    /// Local volatile `Slider` drag preview and `ScrollRect` offsets (0-Byte network · s-868).
    world_ui_volatile: crate::world_ui::WorldUiVolatileState,
    dual_editor: crate::dual_editor::DualEditorInteraction,
    /// Shared spatial `NodeBrowser` panel controller (s-1059).
    node_browser: crate::node_browser::NodeBrowserController,
    /// Latest frame World UI widget hit (for cursor kind, laser tip, and wheel scroll routing).
    world_ui_hit: Option<crate::world_ui::WorldUiHit>,
    /// Merged Lens + Dash/Context headers for one upload.
    ui_upload_headers: Vec<crate::spatial_lens::GpuPanelHeader>,
    ui_upload_prims: Vec<crate::spatial_lens::GpuUiPrim>,
    /// Rate-limit "grab miss" logs.
    last_grab_miss_log: Option<std::time::Instant>,
    /// Throttle Grab Shift+wheel Scale scrub puts (same floor as Gizmo · s-696).
    last_grab_scale_scrub: Option<std::time::Instant>,
    /// Transient in-world HUD toast (Grab host reject / miss hint · #407).
    hud_toast: hud_toast::HudToastState,
    /// Desktop 3D idle controls hint HUD (`[Esc] Menu` after 3s idle · #361).
    hud_help: hud_help::HudHelpState,
    /// In-flight Auth HTTP (+ join) worker: `(auth_work_epoch, rx)` (x002e / x007c).
    auth_job: Option<(u64, Receiver<AuthJobOutcome>)>,
    /// In-flight `GET /api/v1/auth/me` affiliation fetch guarded by epoch + `user_id` (s-964).
    affiliation_job: Option<session_flow::AffiliationJob>,
    /// Waiting-shell host-session poll (x0080); off UI thread so ureq never blocks paint.
    waiting_session_job: Option<Receiver<WaitingSessionSnapshot>>,
    /// Last observed Desktop input ownership (READY / vr_active edges).
    last_owns_input: bool,
    /// Last applied [`SharedState::pending_mesh_epoch`] (x007d remount).
    mesh_epoch: u64,
    /// After Join/Host ticket OK: show "Binding room bus…" for one paint, then bind.
    pending_room_bind: Option<PendingRoomBind>,
    /// Set after "Binding…" has been drawn once; [`Self::poll_pending_room_bind`] then runs bind.
    room_bind_progress_painted: bool,
    /// Dedicated room-session worker + generation fence (s-1217).
    session_async: SessionAsync,
    /// Last `set_ime_allowed` value (avoid redundant winit calls · x00fa).
    ime_allowed_latched: bool,
    /// Last `set_ime_cursor_area` physical `(pos, size)` sent to winit (s-975).
    ime_cursor_area_latched: Option<([f32; 2], [f32; 2])>,
    /// Coalesced Desktop viewport snapshot + resize/DPI commit state (s-975).
    viewport: DesktopViewportController,
    /// True when queued resize/DPI cleared Dash hover/pressed without rebuilding yet (s-975).
    viewport_pointer_cleared: bool,
    /// Lazy, bounded catalog thumbnail cache + GPU atlas tile uploader (s-992).
    catalog_thumbnails: crate::system_ui::catalog_thumbnails::CatalogThumbnailCache,
    /// Active `(logged_in_as, assets_url, world_url)` scope; changes wipe thumbnail cache & GPU atlas.
    last_thumb_scope: Option<(String, String, String)>,
    /// Client-local onboarding garden crystal interaction state (s-982; non-persistent).
    garden: crate::gateway_scene::GardenInteractionState,
    /// Client-local first-person garden locomotion & camera state (s-1027; non-persistent).
    garden_locomotion: crate::gateway_scene::GardenLocomotionState,
    /// Client-local first-person garden 3D laser grab controller (s-1034; non-persistent).
    garden_laser_grab: crate::gateway_scene::GardenLaserGrabController,
    /// Latest per-frame garden laser target feedback for Desktop 3D laser rendering (s-1034).
    garden_laser_feedback: crate::gateway_scene::GardenLaserFeedback,
    /// Single lifecycle & handoff controller for garden input/render/transient resources (s-984).
    garden_handoff: crate::gateway_scene::GardenHandoffController,
    /// Optional progressive scenery & particle staging controller (s-985).
    garden_scenery: crate::gateway_scene::GardenSceneryController,
    /// `Ime::Commit` → KeyEvent echo suppress (Commit-only note · x00fa).
    ime_suppress_key_text: Option<(String, std::time::Instant)>,
    /// One-shot Enter suppress right after `Ime::Commit` so composition-confirm Enter never submits (s-978).
    ime_suppress_enter_at: Option<std::time::Instant>,
    /// Device-agnostic Personal Spatial Lens controller (S10 · shared API with OpenXR).
    /// Toggle with `I` or Context Radial `Inspector`; activate row with `F`.
    lens: SpatialLensController,
    /// Common Tools equip & per-tool state machine (s-933 · Dev Tool s-701 / s-720).
    tools: crate::tools::ToolEquipState,
    /// Whether the 3D Gizmo cached in `lens.gizmo` should be drawn this frame (S14).
    gizmo_mesh_visible: bool,
    /// Optional frame pacing interval from `ALCHEMY_MAX_FPS` (default `None` = Poll · #574).
    frame_interval: Option<std::time::Duration>,
    /// Next scheduled redraw deadline when `frame_interval` is active.
    next_redraw_at: Option<std::time::Instant>,
    /// Optional Profile local Mock AI consent & process controller (s-998; omitted from standard builds).
    #[cfg(feature = "ai-experimental")]
    ai_consent: crate::ai_consent::AiConsentController,
    /// Single-flight Desktop drag-and-drop avatar import controller (s-1153).
    avatar_import: crate::avatar_import::AvatarImportController,
}
