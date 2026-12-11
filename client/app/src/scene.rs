//! Shared scene GPU (Coin + floor + grabbable boxes + remote user_roots).
//!
//! MoveIntent carries Grab hold fields for x0011 (host kinematic follow).
//! `CameraLook` is Desktop-local (x0012); not published on Zenoh.
//!
//! Guarantees: draw with caller-supplied view/proj; grabbable boxes from Manifest (x0027);
//! remote roots in the protocol user_root band (x0015 / x009b);
//! remounted world GLBs keyed by blake3, drawn at each Manifest mesh entry pose with the matching
//! GPU asset (multi-GLB; dynamic draw uniform pool);
//! [`SharedState::asset_status`] sticky Home overlay for auth asset failure (x0048);
//! empty shell skips floor+world mesh (MainHub; x007d);
//! [`SceneGpu::apply_world_mesh_state`] + [`SharedState::pending_world_mesh`] for Manifest remount;
//! Epoch Prev/Curr GPU interpolate before the world pass (x0090); mesh/box **display TRS** from
//! `epoch_out` (x0091; full active pack; no readback);
//! [`SharedState::begin_display_frame`] freezes α/PrevCurr/pose cache once per frame; Grab /
//! coin Y / GPU upload / FPS eye / XR floor anchor all read that snap (x002b / x0091 / x0092);
//! mesh/box/remote draws skip non-finite or runaway display TRS / scale_mul (#314).
//! Non-guarantees: draw slots beyond [`MAX_DRAW_UNIFORM_CAPACITY`]; GET failure auto-retry for the same blake3
//! within a session (sticky until Leave / re-Join); color on tape (height gradient uses display Y
//! when mirrored); healing the underlying sticky pose (skip only); TPS / Live camera modes;
//! XR swapchain ownership, system_ui layout, avatar GLB.
//! Abolished: Curr-only `EntityPose` as authority for on-screen draw/Grab/eye TRS.
//! Leave / liveliness token ownership lives here; put/undeclare is `room::leave_room` (re-exported as `crate::leave_room`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Manifest cuboid defs shared by draw / Grab (Arc swap on Manifest apply).
#[derive(Clone, Default)]
pub struct BoxDefs {
    pub grabbable: HashSet<u32>,
    pub half_extents: HashMap<u32, f32>,
}

use winit::window::Window;

use anyhow::{Context, Result};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use alchemy_protocol::scene_entry_is_user_root;

use crate::auth::AuthGate;
use crate::mesh::CpuMesh;

/// Fallback mesh entity before Manifest arrives (fixture / smoke).
pub use alchemy_shared_sim::demo::DEMO_MESH_ENTITY_ID as MESH_ENTITY_ID;
/// Sentinel: Presence has not assigned a local user_root yet.
pub const LOCAL_USER_ROOT_UNSET: u32 = 0;

/// Sentinel for [`SharedState::last_acked_intent_seq`] before any Room frame ack is observed (#565).
pub const ACKED_INTENT_SEQ_UNSET: u64 = u64::MAX;
/// Initial dynamic draw uniform pool capacity (grows automatically as needed; S23).
pub const INITIAL_DRAW_UNIFORM_CAPACITY: usize = 64;
/// Upper bound on dynamic draw uniform slots per pass (S23).
pub const MAX_DRAW_UNIFORM_CAPACITY: usize = 65_536;
/// Multi-GLB download channel capacity headroom (`room.rs`; draw slot cap removed in S23).
pub const MESH_DRAW_SLOTS: usize = 64;
/// Default half-extent when Manifest omits per-entity size.
pub use alchemy_shared_sim::DEFAULT_BOX_HALF_EXTENT as BOX_HALF_EXTENT;
/// Placeholder size for remote player (meters half-extent).
pub const REMOTE_ROOT_HALF_EXTENT: f32 = 0.25;
/// Draw-skip ceilings (#314): far beyond demo/play volumes; not host OOB policy.
const DRAW_SAFE_MAX_ABS_POS: f32 = 1.0e4;
const DRAW_SAFE_MAX_ABS_SCALE: f32 = 1.0e3;
/// Guest Room Token probe cadence for `room_key_epoch` (x007e; matches host ≈15s sync).
pub const ROOM_KEY_EPOCH_PROBE: Duration = Duration::from_secs(15);
/// Pending AEAD grace before hard KeyStale (x00d5; ≈ host `DEFAULT_PREV_GRACE` / Token TTL).
pub const PENDING_ROOM_AEAD_GRACE: Duration = Duration::from_secs(300);

/// Shared Room AEAD key bytes (x0069 / x00d5).
pub type RoomAeadKey = Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>;
/// Dual-open snapshot: `(current_key, current_epoch, prev, bus_generation)` (x00d5).
pub type RoomAeadOpenView = (RoomAeadKey, u64, Option<(RoomAeadKey, u64)>, u64);

/// Stashed next `(room_key, epoch)` while live AEAD still opens residual old ciphertext (x00d5).
#[derive(Clone, Debug)]
pub struct PendingRoomAead {
    pub key: RoomAeadKey,
    pub epoch: u64,
    pub deadline: Instant,
}

/// Decision for Token refresh vs live `(room_key, epoch)` (x007e / x00d5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefreshAeadAction {
    /// Same epoch, not KeyStale — sync live bytes.
    Commit,
    /// Token epoch advanced by exactly 1 — stash pending; dual-open until Manifest commit (x00d5).
    PreparePending,
    /// Hard stop — UI must Rejoin (grace fail, already KeyStale, or epoch gap > 1).
    KeyStale,
    /// Token epoch below live — refuse (monotonic fail-closed).
    IgnoreBackward,
    /// Already KeyStale and Token epoch equals live — do not clear via commit.
    /// (Lower epochs take [`IgnoreBackward`] first.)
    IgnoreWhileStale,
}

/// Pure refresh policy (x00d5): `+1` → PreparePending; hard-stale or gap `>1` → KeyStale.
pub(crate) fn refresh_aead_action(
    live_epoch: u64,
    token_epoch: u64,
    key_stale: bool,
) -> RefreshAeadAction {
    if token_epoch > live_epoch {
        if key_stale || token_epoch > live_epoch.saturating_add(1) {
            // Hard-stale, or skipped a generation (host current+prev only) — Rejoin.
            RefreshAeadAction::KeyStale
        } else {
            RefreshAeadAction::PreparePending
        }
    } else if token_epoch < live_epoch {
        RefreshAeadAction::IgnoreBackward
    } else if key_stale {
        RefreshAeadAction::IgnoreWhileStale
    } else {
        RefreshAeadAction::Commit
    }
}

/// Under `room_key` → `pending` lock order: install pending into live only when bus is up
/// and live key still present. Clears pending **after** copying the Arc (x00d5).
pub(crate) fn commit_pending_into_live(
    live_key: &mut Option<Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>>,
    pending: &mut Option<PendingRoomAead>,
    opened_epoch: u64,
    bus_started: bool,
) -> Option<(Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>, u64)> {
    if !bus_started || live_key.is_none() {
        return None;
    }
    let p = pending.as_ref()?;
    if p.epoch != opened_epoch {
        return None;
    }
    let key = Arc::clone(&p.key);
    let epoch = p.epoch;
    *live_key = Some(Arc::clone(&key));
    *pending = None;
    Some((key, epoch))
}

/// Under pending lock: if deadline passed, take pending and return its epoch (x00d5).
pub(crate) fn take_pending_if_grace_expired(
    pending: &mut Option<PendingRoomAead>,
    now: Instant,
) -> Option<u64> {
    match pending.as_ref() {
        Some(p) if now >= p.deadline => {
            let epoch = p.epoch;
            *pending = None;
            Some(epoch)
        }
        _ => None,
    }
}

/// Soft-TTL / Join live commit: drop pending unless it is **ahead** of `commit_epoch`
/// (delayed same-epoch response must not wipe a newer seamless stash · x00d5 §8).
pub(crate) fn clear_pending_unless_newer(pending: &mut Option<PendingRoomAead>, commit_epoch: u64) {
    let keep_newer = pending.as_ref().is_some_and(|p| p.epoch > commit_epoch);
    if !keep_newer {
        *pending = None;
    }
}

pub fn is_user_root_entity(id: u32) -> bool {
    scene_entry_is_user_root(id)
}
/// Half-extent of Desktop floor (meters). Larger so loco is obvious.
const FLOOR_EXTENT: f32 = 20.0;
/// Default eye height if user_root not yet received.
const DEFAULT_EYE_Y: f32 = 1.6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityPose {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Unit quaternion xyzw (identity when unset).
    pub qx: f32,
    pub qy: f32,
    pub qz: f32,
    pub qw: f32,
    /// Frame scale (multiplies Manifest half_extent / mesh visual size).
    pub sx: f32,
    pub sy: f32,
    pub sz: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Default for EntityPose {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        }
    }
}

impl EntityPose {
    pub fn position(self) -> Vec3 {
        Vec3::new(self.x, self.y, self.z)
    }

    /// Wire quat → glam; zero-length (proto3 unset) → identity.
    pub fn rotation(self) -> glam::Quat {
        let q = glam::Quat::from_xyzw(self.qx, self.qy, self.qz, self.qw);
        if q.length_squared() < 1e-12 {
            glam::Quat::IDENTITY
        } else {
            q.normalize()
        }
    }

    /// Wire scale; all-zero (proto3 unset) → (1,1,1).
    pub fn scale(self) -> Vec3 {
        let s = Vec3::new(self.sx, self.sy, self.sz);
        if s.length_squared() < 1e-12 {
            Vec3::ONE
        } else {
            s
        }
    }

    pub fn color(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Draw gate for mesh/box/remote: reject non-finite TRS and runaway translation/scale.
    ///
    /// Broken clip-space triangles (often tinted by the mesh height gradient) can fill the
    /// screen until Leave clears world state (#314). Host publish already drops non-finite
    /// wire poses; this covers client prediction, epoch display rows, and finite-but-huge scale.
    /// Thresholds are client draw-only ceilings ([`DRAW_SAFE_MAX_ABS_POS`] /
    /// [`DRAW_SAFE_MAX_ABS_SCALE`]), not host OOB / sanitize policy.
    pub fn is_draw_safe(self) -> bool {
        let pos_ok = self.x.is_finite()
            && self.y.is_finite()
            && self.z.is_finite()
            && self.x.abs() <= DRAW_SAFE_MAX_ABS_POS
            && self.y.abs() <= DRAW_SAFE_MAX_ABS_POS
            && self.z.abs() <= DRAW_SAFE_MAX_ABS_POS;
        let rot_ok = self.qx.is_finite()
            && self.qy.is_finite()
            && self.qz.is_finite()
            && self.qw.is_finite();
        let s = self.scale();
        let scale_ok = s.is_finite()
            && s.x.abs() <= DRAW_SAFE_MAX_ABS_SCALE
            && s.y.abs() <= DRAW_SAFE_MAX_ABS_SCALE
            && s.z.abs() <= DRAW_SAFE_MAX_ABS_SCALE;
        pos_ok && rot_ok && scale_ok
    }

    pub fn is_user_root(id: u32) -> bool {
        is_user_root_entity(id)
    }
}

/// Reject non-finite / runaway `scale_mul` (Manifest half_extent, mesh visual scale, …).
fn scale_mul_draw_safe(scale_mul: Vec3) -> bool {
    scale_mul.is_finite()
        && scale_mul.x.abs() <= DRAW_SAFE_MAX_ABS_SCALE
        && scale_mul.y.abs() <= DRAW_SAFE_MAX_ABS_SCALE
        && scale_mul.z.abs() <= DRAW_SAFE_MAX_ABS_SCALE
}

/// Client-local yaw/pitch look (Desktop mouse-look; XR emulator head/hand).
///
/// Convention: positive yaw turns toward +X when facing −Z (`sin(yaw)` forward X);
/// positive pitch looks up. Position comes from host user_root on Desktop.
#[derive(Clone, Copy, Debug)]
pub struct CameraLook {
    pub yaw: f32,
    pub pitch: f32,
}

impl Default for CameraLook {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
        }
    }
}

impl CameraLook {
    /// Apply raw mouse delta. `dx` right / `dy` down in pixels.
    /// Positive `dx` increases yaw (turn right toward +X when looking down −Z).
    pub(crate) fn apply_mouse_delta(
        self,
        dx: f64,
        dy: f64,
        sensitivity: f32,
        pitch_limit: f32,
    ) -> Self {
        Self {
            yaw: self.yaw + (dx as f32) * sensitivity,
            pitch: (self.pitch - (dy as f32) * sensitivity).clamp(-pitch_limit, pitch_limit),
        }
    }
}

/// Clear Desktop yaw/pitch on Leave so re-Join starts at default facing (#327).
pub(crate) fn reset_camera_look(look: &Mutex<CameraLook>) {
    if let Ok(mut guard) = look.lock() {
        *guard = CameraLook::default();
    }
}

/// Shared locomotion + Grab hold intent published on Zenoh (mode-agnostic).
#[derive(Clone, Copy, Debug, Default)]
pub struct MoveIntent {
    pub move_x: f32,
    pub move_y: f32,
    pub move_z: f32,
    pub buttons: u32,
    /// When true (dash open), publisher forces move zeros (Grab also cleared).
    pub suppress: bool,
    /// Grabbable entity while GRAB held (`0` = none). XR grip or Desktop RMB (x0013).
    pub grab_entity_id: u32,
    /// World-space aim origin (meters): XR controller aim / Desktop eye (user_root).
    pub aim_x: f32,
    pub aim_y: f32,
    pub aim_z: f32,
    /// Optional desired world-space quaternion (xyzw) while grabbing (all-zero = unchanged; #562).
    pub grab_rot: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MeshVertex {
    position: [f32; 3],
    normal: [f32; 3],
    tangent: [f32; 4],
    uv0: [f32; 2],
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
    /// `z` = co-editing presence outline mode (S10: `0.0` none, `1.0` self, `2.0` peer). `w` reserved.
    pub opacity: [f32; 4],
    /// `xyz` = world-space camera position for specular view vector `V`. `w` = `0.0`.
    pub camera_pos: [f32; 4],
}

/// IEC 61966-2-1 sRGB → Linear channel conversion (clamped to `[0, 1]`, non-finite → `0.0`).
#[inline]
fn srgb_to_linear_channel(c: f32) -> f32 {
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
fn srgb_rgba_to_linear(rgba: [f32; 4]) -> [f32; 4] {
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

    fn identity_rot() -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    /// Floor / CPU-TRS fallback: full model in `model_override`. `color` is sRGB RGBA.
    fn with_model(view_proj: Mat4, model: Mat4, color: [f32; 4]) -> Self {
        Self {
            view_proj: view_proj.to_cols_array_2d(),
            color: srgb_rgba_to_linear(color),
            scale_mul: [1.0, 1.0, 1.0],
            pack_index: crate::epoch_view::PACK_INDEX_MODEL_OVERRIDE,
            extra_rot: Self::identity_rot(),
            model_override: model.to_cols_array_2d(),
            opacity: Self::OPAQUE,
            camera_pos: [0.0; 4],
        }
    }

    /// Set world-space camera position for PBS specular evaluation (non-finite → origin).
    fn with_camera_pos(mut self, pos: Vec3) -> Self {
        let p = if pos.is_finite() { pos } else { Vec3::ZERO };
        self.camera_pos = [p.x, p.y, p.z, 0.0];
        self
    }

    /// Same uniforms drawn with `opacity` (clamped; non-finite → `0.0`, i.e. not drawn).
    fn with_opacity(mut self, opacity: f32) -> Self {
        let o = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.opacity[0] = o;
        self
    }

    /// Set whether `fs_main` must apply Linear→sRGB encoding (true for non-sRGB targets).
    fn with_encode_srgb(mut self, encode_srgb: bool) -> Self {
        self.opacity[1] = if encode_srgb { 1.0 } else { 0.0 };
        self
    }

    /// Set co-editing SoftLease presence outline mode (S10: `0.0` none, `1.0` self, `2.0` peer).
    fn with_presence_outline(mut self, mode: f32) -> Self {
        self.opacity[2] = if mode.is_finite() { mode } else { 0.0 };
        self
    }

    /// Epoch `out[pack_index]` TRS × `scale_mul` × `extra_rot`.
    fn with_epoch(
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

/// Pose table + tick gate under one lock (x0023: snapshot/delta race-free).
#[derive(Default)]
pub struct WorldView {
    pub last_frame_tick: Option<u64>,
    /// True when [`Self::last_frame_tick`] was committed by Room `…/frame` or snapshot (x00c0).
    /// False after a partial cell apply so same-tick Room may override under 併読,
    /// and additional cell samples may merge (x00c3).
    pub last_frame_from_room: bool,
    /// Entity ids that survived a cell upsert on the current [`Self::last_frame_tick`]
    /// (x00c3). Later same-tick removes skip a guarded id only when **that id** has no
    /// upsert in the same frame (per-id remove-only → cross-cell upsert wins). If the
    /// frame also upserts the id, within-frame remove still wins.
    /// Cleared on tick advance / Room / snapshot. Opt-in hot path only; grows with distinct
    /// dirty upsert ids per tick (no hard cap — reuse via clear at tick boundary; cell 既定化
    /// 時は dirty 予算と合わせて見直す).
    pub cell_tick_upsert_guard: std::collections::HashSet<u32>,
    pub entities: std::collections::HashMap<u32, EntityPose>,
    /// Latest wire `Entity.holder` per Frame/Snapshot-applied entity id (synced on upsert /
    /// remove / replace / prune / LOD; Manifest-only initial seeds before first Frame stay absent
    /// and fall back to the distance heuristic; #558).
    pub entity_holders: std::collections::HashMap<u32, u32>,
}

/// Side effect for [`SharedState::try_apply_world_remount`] (x007d / #354).
#[derive(Debug, Clone)]
pub enum RemountedBlake3Update {
    Unchanged,
    /// Insert one successfully remounted blake3 (multi-GLB set).
    Insert(String),
    /// Clear the whole remounted set (Leave / host-generation / no-mesh Manifest).
    Clear,
}

/// Side effect for [`SharedState::try_apply_world_remount`] (x007d).
#[derive(Debug, Clone)]
pub enum AssetStatusUpdate {
    Unchanged,
    Clear,
    Set(String),
}

/// Cumulative pending world-mesh state for Desktop + XR companion remount (#354).
///
/// Surfaces clone this when [`SharedState::pending_mesh_epoch`] advances. Dual surfaces each
/// keep their own applied epoch and re-read the same cumulative snapshot (no drain).
#[derive(Clone, Debug, Default)]
pub struct PendingWorldMeshState {
    /// MainHub / Leave: skip floor + world GLB draw.
    pub empty_shell: bool,
    /// blake3 hex → CPU mesh (ignored when `empty_shell`).
    pub meshes: HashMap<String, CpuMesh>,
    /// Per-entity and room-wide vertex/VRAM budget tracker (S16).
    pub budget: crate::asset_decode_budget::RoomAssetBudgetTracker,
}

impl PendingWorldMeshState {
    pub fn empty_shell() -> Self {
        Self {
            empty_shell: true,
            meshes: HashMap::new(),
            budget: crate::asset_decode_budget::RoomAssetBudgetTracker::standard(),
        }
    }

    #[cfg(test)]
    pub fn upsert(&mut self, blake3: String, mesh: CpuMesh) {
        self.empty_shell = false;
        self.meshes.insert(blake3, mesh);
    }

    /// Admit `mesh` under per-entity and room-wide vertex/VRAM caps (S16).
    ///
    /// When over budget, stores a lightweight fallback cube instead of the heavy mesh and
    /// returns `Some(reason)` so callers can surface status without stalling or crashing.
    pub fn upsert_with_budget(&mut self, blake3: String, mesh: CpuMesh) -> Option<String> {
        use crate::asset_decode_budget::{estimate_mesh_usage, RoomAssetBudgetDecision};
        self.empty_shell = false;
        let usage = estimate_mesh_usage(
            mesh.positions.len(),
            mesh.indices.len(),
            mesh.base_color.as_ref().map(|i| (i.width, i.height)),
        );
        match self.budget.try_admit(&blake3, usage) {
            RoomAssetBudgetDecision::Accept => {
                self.meshes.insert(blake3, mesh);
                None
            }
            RoomAssetBudgetDecision::FallbackBox { reason } => {
                self.meshes
                    .insert(blake3, crate::mesh::placeholder_error_mesh());
                Some(reason)
            }
        }
    }

    pub fn retain_keys(&mut self, keep: &HashSet<String>) {
        self.meshes.retain(|blake3, _| keep.contains(blake3));
        self.budget.retain(keep);
    }

    pub fn clear_to_empty_shell(&mut self) {
        self.empty_shell = true;
        self.meshes.clear();
        self.budget.clear();
    }

    /// Joined room with no mesh blake3: keep floor path off empty-shell, drop GLB cache.
    pub fn clear_meshes_keep_session(&mut self) {
        self.empty_shell = false;
        self.meshes.clear();
        self.budget.clear();
    }
}

/// In-flight Inventory Take out spawn batch (#355).
///
/// Guarantees: pending op_ids, put-loop open flag, sticky reject, and status share one
/// mutex so EditCommit / put Done / abandon cannot TOCTOU each other.
/// Non-guarantees: wire reject detail beyond `EditReject` codes.
#[derive(Debug, Default)]
pub struct InventorySpawnBatch {
    /// Monotonic id for the open batch; stale workers must not touch a newer one.
    pub generation: u64,
    pub pending_op_ids: HashSet<u64>,
    /// True while paced puts are still in progress.
    pub puts_active: bool,
    /// True after abandon/put-fail/discard — further commits must not write status.
    pub abandoned: bool,
    pub had_reject: bool,
    pub status: Option<String>,
}

/// Dual-AST Ring 2 volatile visual overrides received via `RenderFrame.visual_overrides` (S24).
///
/// Applied ephemerally in `FrameLightsPacker` and `MaterialTableGpu` without mutating Ring 1
/// `SceneStore` or bumping `scene_rev`.
#[derive(Debug, Default, Clone)]
pub struct VolatileVisualOverrides {
    /// Monotonic revision bumped only when `material_emissive` entries change (S24).
    pub emissive_rev: u64,
    pub light_intensity: HashMap<u64, f32>,
    pub material_emissive: HashMap<u64, [f32; 3]>,
}

impl VolatileVisualOverrides {
    pub fn apply_wire(&mut self, overrides: &[alchemy_protocol::VolatileVisualOverride]) {
        if overrides.is_empty()
            && self.light_intensity.is_empty()
            && self.material_emissive.is_empty()
        {
            return;
        }
        self.light_intensity.clear();
        let mut next_emissive: HashMap<u64, [f32; 3]> = HashMap::new();
        for ov in overrides {
            match ov.kind {
                1 if ov.v0.is_finite() => {
                    self.light_intensity.insert(ov.component_id, ov.v0.max(0.0));
                }
                2 if ov.v0.is_finite() && ov.v1.is_finite() && ov.v2.is_finite() => {
                    next_emissive.insert(
                        ov.component_id,
                        [ov.v0.max(0.0), ov.v1.max(0.0), ov.v2.max(0.0)],
                    );
                }
                _ => {}
            }
        }
        if self.material_emissive != next_emissive {
            self.material_emissive = next_emissive;
            self.emissive_rev = self.emissive_rev.wrapping_add(1);
        }
    }

    pub fn clear(&mut self) {
        self.light_intensity.clear();
        if !self.material_emissive.is_empty() {
            self.material_emissive.clear();
            self.emissive_rev = self.emissive_rev.wrapping_add(1);
        }
    }
}

pub struct SharedState {
    /// Local camera / aim follows this host entity (`LOCAL_USER_ROOT_UNSET` until Presence).
    pub local_user_root: AtomicU32,
    /// Active `room_id` for Zenoh keys (x0017). Mutex so Worlds catalog can retarget (x007c).
    pub room_id: Mutex<Arc<str>>,
    /// Zenoh key channel secret from Room Token (x004e); `None` until join.
    pub wire_cap: Mutex<Option<Arc<str>>>,
    /// Room AEAD key from Room Token (x0069); `None` until join.
    pub room_key: Mutex<Option<Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>>>,
    /// Room key epoch from Token (x007e); paired with `room_key` for AEAD AAD.
    pub room_key_epoch: AtomicU64,
    /// Hard KeyStale — UI must Rejoin / Leave (x007e / x00d5 grace fail).
    /// Soft epoch advance uses [`Self::pending_room_aead`] instead (seamless path).
    pub key_stale: AtomicBool,
    /// Next `(key, epoch)` while live still opens residual old ciphertext (x00d5).
    pub pending_room_aead: Mutex<Option<PendingRoomAead>>,
    /// Wire AEAD generation — bumped on pending commit / KeyStale / Leave (x00d5).
    pub bus_generation: AtomicU64,
    /// Next guest Room Token probe for epoch detection (x007e; ≈ host 15s sync).
    pub room_key_epoch_probe_at: Mutex<Option<Instant>>,
    /// Rate-limit AEAD-fail → Token refresh nudges.
    pub aead_key_refresh_nudge_at: Mutex<Option<Instant>>,
    /// Once true, manifest/frame/presence/input subscribers are running (x004e).
    /// Cleared on Leave and before re-attach after Zenoh reopen.
    pub room_bus_started: std::sync::atomic::AtomicBool,
    /// One-shot: allocate wrote new `ZENOH_TLS_*`; next `bind_room_after_join` must reopen.
    /// Env alone must not trigger reopen (would orphan subscribers on an already-running bus).
    pub mtls_reopen_pending: std::sync::atomic::AtomicBool,
    /// Raised by the Manifest apply (under the Manifest watermark lock) when the host generation
    /// advanced, lowered when [`Self::reset_for_host_generation`] finished renewing the Intent
    /// session (or on Leave). Voice (x0151) never arms while it is up.
    pub host_rotation_in_flight: std::sync::atomic::AtomicBool,
    /// World JWKS cache (retargeted when onboarding switches operator).
    pub world_jwks: Arc<alchemy_client_trust::WorldJwks>,
    /// World JWKS verifiers for Manifest path (needed for late Home→Join bus start).
    pub manifest_seal: Arc<alchemy_client_trust::ManifestSealVerifier>,
    pub host_attest: Arc<alchemy_client_trust::HostAttestationVerifier>,
    /// Mutable so onboarding Step1 can switch Official / Custom without restart.
    pub auth_url: Mutex<String>,
    pub world_url: Mutex<String>,
    pub assets_url: Mutex<String>,
    /// Saved for join / prefs; Zenoh open still happens at join time.
    pub zenoh_connect: Mutex<String>,
    /// Auth + Room Token gate (x0018). Intent publishes only when `room_token` is set.
    pub auth: Mutex<AuthGate>,
    /// Ed25519 Intent session while joined (x0023).
    pub intent_session: Mutex<Option<crate::intent_session::IntentSession>>,
    /// Host-generation rotate: new key held here until Room Token arrives (x003e).
    /// Live publisher keeps `intent_session` (old key + old Token) until atomic commit.
    /// Install / clear only under lock order auth → intent_session → pending.
    pub pending_intent_session: Mutex<Option<crate::intent_session::IntentSession>>,
    /// Earliest time + last wait for pending Token fetch backoff (world outage).
    pub pending_retry: Mutex<Option<(Instant, Duration)>>,
    /// Host Frame verify key from Manifest `host_pub` (x0023).
    pub host_pub: Mutex<Option<Vec<u8>>>,
    /// Last accepted Manifest `(host_generation, revision)` watermark (x003a).
    pub manifest_gen_rev: Mutex<Option<alchemy_protocol::generation_gate::GenRev>>,
    /// Monotonic tip of **accepted** `EditCommit.scene_rev` (host live tip; x00b3).
    /// Used as `EditProposal.base_scene_rev` — not overlay/Manifest revision; rejects do not update.
    pub last_edit_scene_rev: Mutex<Option<u64>>,
    /// Latest host-verified 32-byte `op_chain_hash` matching `last_edit_scene_rev` (S16).
    pub last_op_chain_hash: Mutex<[u8; 32]>,
    /// Pending Room Save `EditProposal.op_id` awaiting `EditCommit` (x00b7).
    pub pending_save_op_id: Mutex<Option<u64>>,
    /// Latest Save status for Dash (`saved` / `forbidden` / `conflict` / …).
    pub room_save_status: Mutex<Option<String>>,
    /// Take out spawn batch: pending op_ids + status under one lock (#355).
    pub inventory_spawn_batch: Mutex<InventorySpawnBatch>,
    /// Last accepted Manifest `world_seal` for PlaceRead issuance (x006c).
    pub last_world_seal: Mutex<Option<String>>,
    /// Last accepted Presence watermark (x003a); generation must match Manifest.
    pub presence_gen_rev: Mutex<Option<alchemy_protocol::generation_gate::GenRev>>,
    /// Zenoh liveliness token while joined (x0022 `sub`+`jti`). Drop/undeclare on leave.
    pub liveliness: Mutex<Option<zenoh::liveliness::LivelinessToken>>,
    /// Previous liveliness key retained one Intent put after refresh rebind (x0022).
    pub liveliness_prev: Mutex<Option<zenoh::liveliness::LivelinessToken>>,
    /// Entity poses + last applied frame tick (single mutex).
    pub world: Mutex<WorldView>,
    /// Wall time of last accepted host signal (Frame / Presence / Manifest).
    /// Empty-delta hosts do not advance `net_tick` (x0024); stall UX must not rely on tick alone.
    pub last_host_alive_at: Mutex<Option<Instant>>,
    /// Optional localhost Prometheus metrics (x0049); always present, server off unless env.
    pub metrics: Arc<crate::metrics::ClientMetrics>,
    /// Manifest cuboid defs (Grab flags + half_extents); Arc-swapped on apply (x0027).
    pub box_defs: Mutex<Arc<BoxDefs>>,
    /// Primary mesh entity id from Manifest (`blake3` entry); 0 until set.
    pub mesh_entity_id: AtomicU32,
    /// Scene mesh blake3 map for Inventory put-back (x006e); updated on Manifest.
    pub scene_meshes: Mutex<Vec<(u32, String)>>,
    /// Authenticated asset-load failure message for dash Home status (x0048).
    /// `None` when mesh came from assets GET or empty shell / no failure.
    pub asset_status: Mutex<Option<String>>,
    /// Cumulative world meshes for GPU remount (x007d / #354). Written by remount worker;
    /// surfaces poll by epoch and clone the whole snapshot (Desktop + XR).
    pub pending_world_mesh: Mutex<PendingWorldMeshState>,
    /// Bumped on each pending mesh mutation so Desktop + XR companion both remount.
    pub pending_mesh_epoch: AtomicU64,
    /// Successfully remounted blake3 set (multi-GLB); worker skips GET when hex is present.
    pub remounted_blake3: Mutex<HashSet<String>>,
    /// Bumped on Leave and host-generation reset so in-flight remount GET results are discarded (x007d).
    pub remount_generation: AtomicU64,
    /// Bumped on Logout / Leave discard so in-flight auth-http workers abort before
    /// `ensure_running` / `join_room_with_access` commit (x007c).
    pub auth_work_epoch: AtomicU64,
    pub look: Mutex<CameraLook>,
    pub intent: Mutex<MoveIntent>,
    /// XR ↔ Desktop present ownership (x0053). Desktop-only keeps `vr_active=false`.
    pub presentation: crate::surface::PresentationGate,
    /// XR → Desktop one-shot auth credentials (password not in SharedDashLogic).
    pub xr_auth_handoff: Mutex<Option<crate::surface::XrAuthHandoff>>,
    /// XR ↔ Desktop OS IME bridge (preedit / candidates / key inject · x0102).
    pub ime_bridge: crate::surface::ImeBridge,
    /// Dash logical state shared Desktop ↔ XR (x0053). Layout/hover stay per-surface.
    pub dash: Mutex<crate::system_ui::SharedDashStore>,
    /// XR → Desktop Inventory ops with selection payloads (x007f). Desktop owns HTTP/Zenoh.
    pub inventory_peer_actions: Mutex<Vec<crate::system_ui::InventoryPeerRequest>>,
    /// Queued Grab-release `POS_{X,Y,Z}` commits (Desktop / XR → Zenoh input publisher · #565).
    pub grab_release_commits: Mutex<Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit>>,
    /// Last published `InputEvent.intent_seq` (used to floor `held_grab_min_seq` at Grab begin · #565).
    pub last_intent_seq: std::sync::atomic::AtomicU64,
    /// Last Room-frame `acked_intent_seq[local_slot]` (retained across Cell/LOD frames · #565).
    pub last_acked_intent_seq: std::sync::atomic::AtomicU64,
    /// Desktop → XR Drive list + inventory status (x007f). Scene meshes stay on `scene_meshes`.
    pub inventory_mirror: Mutex<crate::system_ui::InventoryMirror>,
    /// XR → Desktop Worlds / Join / Kick ops with payloads (x0124). Desktop owns HTTP/Zenoh.
    pub worlds_peer_actions: Mutex<Vec<crate::system_ui::WorldsPeerRequest>>,
    /// Desktop → XR Worlds catalog + status (x0124).
    pub worlds_mirror: Mutex<crate::system_ui::WorldsMirror>,
    /// On-demand local host-server child (Start session only; Join stays idle).
    pub host_supervisor: Arc<crate::host_supervisor::HostSupervisor>,
    /// Other Presence assignment `sub`s (x0080 handover candidate list; hint only).
    pub presence_peer_subs: Mutex<Vec<String>>,
    /// Peer `sub → (entity_id, session_pub)` from verified Presence (x014d; voice verify in x0151).
    pub presence_peer_sessions:
        Mutex<std::collections::HashMap<String, crate::peer_presence::PeerSession>>,
    /// Peer `sub → entity_id` of **every** other Presence assignment, whether or not the host has
    /// announced a `session_pub` yet (personal space, Voice UI and friend refresh; voice
    /// verification keeps using [`Self::presence_peer_sessions`]). Cleared on Leave.
    pub presence_peer_entities: Mutex<std::collections::HashMap<String, u32>>,
    /// Voice policy (mute / block / mic) + RAM-only report ring (x0151). Cleared on Leave.
    pub voice: crate::voice_control::VoiceRuntime,
    /// Zero-Base Epoch Prev/Curr snapshots + Hierarchy / X-Ray (Ring 3 view).
    pub epoch: crate::epoch_view::EpochViewState,
    /// Local user_root / Grab prediction vs host authority (x00ab).
    pub owned_prediction: Mutex<crate::owned_prediction::OwnedPrediction>,
    /// Lock-free Release/Acquire hint for whether a local Grab hold is active (#558; skips
    /// `WorldView::entity_holders` clone and `owned_prediction` lock on non-grab frames).
    pub has_held_grab: AtomicBool,
    /// Grab-agnostic pending local ops + Release/Acquire emptiness gate (x00e6).
    /// Display only; never mutates Published / EpochSnapshotPair.
    /// Sole mutation API: [`crate::pending_local_ops::PendingLocalGate`] methods.
    pub pending_local: crate::pending_local_ops::PendingLocalGate,
    /// SoftLease chrome hints from EditCommit (x00f3). Display only; not physical Grab.
    pub soft_lease_hints: Mutex<crate::soft_lease_hint::SoftLeaseHintTable>,
    /// Client read-only replica of Ring 1 sparse [`alchemy_shared_sim::SceneStore`] (S2).
    /// Readers load once per frame lock-free; writers publish via `ArcSwap::store`.
    pub scene_store: alchemy_shared_sim::SceneStoreSnapshot,
    /// In-flight client edits awaiting host `EditCommit` (S2; Published non-pollution).
    pub pending_edits: Mutex<crate::pending_edits::PendingEditOverlay>,
    /// Local collaborative Undo / Redo stack with 32-byte CAS preconditions (S9).
    pub undo_stack: Mutex<crate::spatial_lens::undo_stack::UndoStack>,
    /// Latest Undo / Redo status message surfaced on the Context Radial (S9).
    pub undo_status: Mutex<Option<String>>,
    /// Queued XR Context Radial Undo / Redo requests drained by the Zenoh-owning App loop (S9).
    pub undo_requests: Mutex<Vec<crate::spatial_lens::undo_stack::UndoFlightKind>>,
    /// XR Context Radial → Desktop Zenoh queue for grabbed-entity Duplicate (S11).
    pub duplicate_requests: Mutex<Vec<u32>>,
    /// Queued XR Spatial Lens commands drained by the Zenoh-owning App loop (S10).
    pub spatial_lens_commands: Mutex<Vec<crate::spatial_lens::SpatialLensCommand>>,
    /// CreateNode op_ids that should auto-attach a Light component upon host EditCommit (S13).
    pub pending_light_attach_ops: Mutex<HashSet<u64>>,
    /// Dual-AST Ring 2 volatile visual overrides (light intensity / material emissive · S24).
    pub volatile_visual_overrides: Mutex<VolatileVisualOverrides>,
    /// FPS eye TRS frozen with [`Self::begin_display_frame`] (x0092; avoid N× lock per frame).
    /// Keyed by `local_user_root` id so Presence races cannot serve a stale anchor.
    pub(crate) eye_pose_cache: Mutex<Option<(u32, EntityPose)>>,
}

impl SharedState {
    pub fn get_auth_url(&self) -> String {
        self.auth_url
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn get_world_url(&self) -> String {
        self.world_url
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn get_assets_url(&self) -> String {
        self.assets_url
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn get_zenoh_connect(&self) -> String {
        self.zenoh_connect
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Snapshot of the active room id (x0017 / x007c).
    pub fn get_room_id(&self) -> Arc<str> {
        self.room_id
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// First other Presence `sub` for Graceful Handover nomination (x0080).
    pub fn first_presence_peer_sub(&self) -> Option<String> {
        self.presence_peer_subs
            .lock()
            .ok()
            .and_then(|g| g.first().cloned())
    }

    /// Announced `(entity_id, session_pub)` for a remote peer `sub` (x014d).
    /// `None` if the peer is unknown or the host has not announced its key.
    pub fn peer_session(&self, sub: &str) -> Option<crate::peer_presence::PeerSession> {
        self.presence_peer_sessions
            .lock()
            .ok()
            .and_then(|g| g.get(sub).copied())
    }

    /// Retarget room id + seal/attestation verifiers + process `ROOM_ID` env (x007c).
    ///
    /// HostSupervisor children inherit env, so `ROOM_ID` must match before spawn.
    /// Caller must Leave first if already joined (bus keys bind the previous id), and
    /// must restart a supervised host when the id changes (`ensure_running_for_room`).
    pub fn set_room_id(&self, room_id: Arc<str>) {
        if let Err(err) = self.manifest_seal.set_expected_room_id(room_id.as_ref()) {
            log::error!("manifest_seal retarget failed: {err:#}");
        }
        if let Err(err) = self.host_attest.set_expected_room_id(room_id.as_ref()) {
            log::error!("host_attest retarget failed: {err:#}");
        }
        std::env::set_var("ROOM_ID", room_id.as_ref());
        *self.room_id.lock().unwrap_or_else(|p| p.into_inner()) = room_id;
    }

    /// Apply operator endpoints. Always updates SharedState + syncs process env
    /// (`AUTH_URL` / `WORLD_URL` / `ASSETS_URL` / `ZENOH_CONNECT`).
    /// Host child inherits **AUTH/WORLD/ZENOH** at spawn (`ASSETS_URL` is for this
    /// client / tooling; host-server does not read it).
    /// Already-Running host-server keeps its old env — after Official/Custom switch,
    /// stop and Host again so the child picks up new URLs (same as ZENOH retarget).
    /// UI ApplyOperatorEndpoints wins over a prior boot-time env for this process.
    pub fn apply_endpoints(&self, ep: &crate::operator_prefs::Endpoints) {
        let world_changed = self.get_world_url() != ep.world_url;
        *self.auth_url.lock().unwrap_or_else(|p| p.into_inner()) = ep.auth_url.clone();
        *self.world_url.lock().unwrap_or_else(|p| p.into_inner()) = ep.world_url.clone();
        *self.assets_url.lock().unwrap_or_else(|p| p.into_inner()) = ep.assets_url.clone();
        *self.zenoh_connect.lock().unwrap_or_else(|p| p.into_inner()) = ep.zenoh_connect.clone();
        std::env::set_var("AUTH_URL", &ep.auth_url);
        std::env::set_var("WORLD_URL", &ep.world_url);
        std::env::set_var("ASSETS_URL", &ep.assets_url);
        std::env::set_var("ZENOH_CONNECT", &ep.zenoh_connect);
        self.world_jwks.retarget_world(&ep.world_url);
        // Boot env sync often re-applies the same world_url after an initial JWKS fetch —
        // skip a second refresh so a soft-fail cannot wipe a successful first cache.
        if world_changed {
            if let Err(err) = self.world_jwks.refresh() {
                log::warn!("world JWKS refresh after operator switch: {err:#}");
            }
        }
    }

    /// Zero shared locomotion / Grab (x0053 present handoff). Call only on ownership edges.
    pub fn clear_move_intent(&self) {
        if let Ok(mut slot) = self.intent.lock() {
            *slot = MoveIntent::default();
        }
    }

    /// Sticky Home status: if an asset failure is recorded and `home_status` differs,
    /// overwrite it and return `true` (caller may open Home **once** on that edge).
    /// Already-applied overlay returns `false` so Inventory / Settings are not yanked
    /// every `about_to_wait` / redraw (x0048 / x007f handthrough).
    /// Skips while status looks busy (`…` / `...`) so "Signing in…" is not clobbered.
    pub fn overlay_asset_home_status(&self, home_status: &mut String) -> bool {
        if home_status.ends_with('…') || home_status.ends_with("...") {
            return false;
        }
        let guard = self
            .asset_status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(msg) = guard.as_ref() else {
            return false;
        };
        if home_status.as_str() == msg.as_str() {
            return false;
        }
        *home_status = msg.clone();
        true
    }

    /// Remount-worker upsert: under `pending_world_mesh`, require matching
    /// [`Self::remount_generation`] + joined `wire_cap`, then upsert mesh **and** apply
    /// `remounted_blake3` / `asset_status` before releasing the lock (x007d / #354).
    ///
    /// Leave / host-generation invalidate under the same pending lock so a successful mesh
    /// queue cannot be followed by a stale remounted insert (which would skip the same hex on
    /// re-Join while MainHub stayed empty).
    ///
    /// Lock order: `pending_world_mesh` → `wire_cap` (brief) → `remounted_blake3` /
    /// `asset_status` (brief).
    pub fn try_apply_world_remount(
        &self,
        blake3: String,
        mesh: CpuMesh,
        job_generation: u64,
        remounted: RemountedBlake3Update,
        asset_status: AssetStatusUpdate,
    ) -> bool {
        let mut pending = self
            .pending_world_mesh
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.remount_generation.load(Ordering::SeqCst) != job_generation {
            return false;
        }
        if self.wire_cap().is_none() {
            return false;
        }
        let budget_fallback_reason = pending.upsert_with_budget(blake3.clone(), mesh);
        self.pending_mesh_epoch.fetch_add(1, Ordering::SeqCst);
        if let Some(reason) = budget_fallback_reason {
            log::warn!(
                "mesh remount over budget (fallback box) blake3={}: {reason}",
                &blake3[..8.min(blake3.len())]
            );
            Self::apply_remounted_update(&self.remounted_blake3, RemountedBlake3Update::Unchanged);
            Self::apply_asset_status_update(&self.asset_status, AssetStatusUpdate::Set(reason));
        } else {
            Self::apply_remounted_update(&self.remounted_blake3, remounted);
            Self::apply_asset_status_update(&self.asset_status, asset_status);
        }
        true
    }

    /// Remount-worker: joined Manifest with no mesh blake3 — clear GLB cache, keep session shell.
    ///
    /// Bumps [`Self::remount_generation`] after the gate so in-flight GETs snapshotted under the
    /// old generation cannot upsert stale blake3s back into pending.
    pub fn try_apply_world_remount_clear_meshes(
        &self,
        job_generation: u64,
        remounted: RemountedBlake3Update,
        asset_status: AssetStatusUpdate,
    ) -> bool {
        let mut pending = self
            .pending_world_mesh
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.remount_generation.load(Ordering::SeqCst) != job_generation {
            return false;
        }
        if self.wire_cap().is_none() {
            return false;
        }
        pending.clear_meshes_keep_session();
        self.bump_remount_generation();
        self.pending_mesh_epoch.fetch_add(1, Ordering::SeqCst);
        Self::apply_remounted_update(&self.remounted_blake3, remounted);
        Self::apply_asset_status_update(&self.asset_status, asset_status);
        true
    }

    /// Drop pending / remounted blake3s not in the current Manifest set (#354).
    ///
    /// Lock order matches remount apply: `pending_world_mesh` → `remounted_blake3`.
    pub fn prune_pending_world_meshes(&self, keep: &HashSet<String>) {
        let mut pending = self
            .pending_world_mesh
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if pending.empty_shell {
            return;
        }
        let before = pending.meshes.len();
        pending.retain_keys(keep);
        if let Ok(mut remounted) = self.remounted_blake3.lock() {
            remounted.retain(|blake3| keep.contains(blake3));
        }
        if pending.meshes.len() != before {
            self.pending_mesh_epoch.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Leave: bump generation, clear remounted/status, queue empty shell — all under
    /// `pending_world_mesh` so remount cannot write back remounted after clear.
    fn finish_leave_empty_shell(&self) {
        let mut pending = self
            .pending_world_mesh
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.bump_remount_generation();
        Self::apply_remounted_update(&self.remounted_blake3, RemountedBlake3Update::Clear);
        Self::apply_asset_status_update(&self.asset_status, AssetStatusUpdate::Clear);
        pending.clear_to_empty_shell();
        self.pending_mesh_epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Host-generation: bump + clear remounted set under `pending_world_mesh`.
    /// GPU mesh intentionally unchanged until the next remount GET.
    fn invalidate_remount_for_host_generation(&self) {
        let _pending = self
            .pending_world_mesh
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.bump_remount_generation();
        Self::apply_remounted_update(&self.remounted_blake3, RemountedBlake3Update::Clear);
    }

    fn apply_remounted_update(slot: &Mutex<HashSet<String>>, update: RemountedBlake3Update) {
        match update {
            RemountedBlake3Update::Unchanged => {}
            RemountedBlake3Update::Insert(hex) => {
                let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.insert(hex);
            }
            RemountedBlake3Update::Clear => {
                let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.clear();
            }
        }
    }

    fn apply_asset_status_update(slot: &Mutex<Option<String>>, update: AssetStatusUpdate) {
        match update {
            AssetStatusUpdate::Unchanged => {}
            AssetStatusUpdate::Clear => {
                let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                *guard = None;
            }
            AssetStatusUpdate::Set(status) => {
                let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                *guard = Some(status);
            }
        }
    }

    /// If `applied_epoch` is behind the pending epoch, return a cumulative snapshot and advance.
    /// Epoch and state are read under the same lock as remount apply so a concurrent upsert
    /// cannot pair an older epoch with a newer map.
    pub fn pending_mesh_if_newer(&self, applied_epoch: &mut u64) -> Option<PendingWorldMeshState> {
        let guard = self.pending_world_mesh.lock().ok()?;
        let epoch = self.pending_mesh_epoch.load(Ordering::SeqCst);
        if epoch == *applied_epoch {
            return None;
        }
        let state = guard.clone();
        *applied_epoch = epoch;
        Some(state)
    }

    /// Atomically replace `scene_store` and advance `(last_edit_scene_rev, last_op_chain_hash)`
    /// from a verified Snapshot only when `snap_scene_rev` is not behind the live watermark (S16).
    ///
    /// Lock order: `last_edit_scene_rev` → `last_op_chain_hash` (with `scene_store` publish inside
    /// the same critical section). Returns `true` when `scene_store` was updated and callers should
    /// refresh render defs (`sync_render_defs_from_scene_store`).
    pub fn apply_snapshot_scene_and_watermark(
        &self,
        snap_scene_rev: u64,
        room_snap: Option<&alchemy_shared_sim::RoomSnapshot>,
    ) -> bool {
        let Ok(mut rev_slot) = self.last_edit_scene_rev.lock() else {
            return false;
        };
        let Ok(mut hash_slot) = self.last_op_chain_hash.lock() else {
            return false;
        };
        let is_fresh = match (*rev_slot, snap_scene_rev) {
            (Some(prev), rev) if rev > 0 && rev < prev => false,
            (Some(_), 0) => false,
            _ => true,
        };
        if !is_fresh {
            return false;
        }
        let mut updated_scene = false;
        if let Some(snap) = room_snap {
            self.scene_store.replace_from_room_snapshot(snap);
            updated_scene = true;
            if snap_scene_rev != 0 {
                *rev_slot = Some(snap_scene_rev);
            }
            *hash_slot = snap.op_chain_hash;
        } else if snap_scene_rev != 0 && rev_slot.is_none() {
            // Legacy snapshot without embedded RoomSnapshot: seed watermark only on cold join.
            *rev_slot = Some(snap_scene_rev);
        }
        updated_scene
    }

    pub fn remounted_blake3_contains(&self, hex: &str) -> bool {
        self.remounted_blake3
            .lock()
            .ok()
            .is_some_and(|g| g.contains(hex))
    }

    /// Early-out hint before expensive GET. Authoritative apply is
    /// [`Self::try_apply_world_remount`] (mesh + remounted/status under pending lock).
    pub fn remount_apply_allowed(&self, job_generation: u64) -> bool {
        self.remount_generation.load(Ordering::SeqCst) == job_generation
            && self.wire_cap().is_some()
    }

    fn bump_remount_generation(&self) {
        self.remount_generation.fetch_add(1, Ordering::SeqCst);
    }

    /// Invalidate in-flight auth-http / join / host workers (Logout, XR leave).
    pub fn bump_auth_work_epoch(&self) -> u64 {
        self.auth_work_epoch.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn auth_work_epoch(&self) -> u64 {
        self.auth_work_epoch.load(Ordering::SeqCst)
    }

    pub fn auth_work_is_current(&self, epoch: u64) -> bool {
        self.auth_work_epoch() == epoch
    }

    pub fn local_user_root(&self) -> u32 {
        self.local_user_root.load(Ordering::Relaxed)
    }

    pub fn set_local_user_root(&self, entity_id: u32) {
        let prev = self.local_user_root.swap(entity_id, Ordering::Relaxed);
        if prev != entity_id {
            self.last_acked_intent_seq
                .store(ACKED_INTENT_SEQ_UNSET, Ordering::Release);
        }
        // Anchor changed — drop Redraw-frame eye cache until next begin_display_frame.
        if let Ok(mut slot) = self.eye_pose_cache.lock() {
            *slot = None;
        }
    }

    pub fn is_grabbable(&self, id: u32) -> bool {
        self.box_defs_snapshot().grabbable.contains(&id)
    }

    /// Cheap Arc clone of Manifest box defs (draw / Grab hot paths).
    pub fn box_defs_snapshot(&self) -> Arc<BoxDefs> {
        self.box_defs
            .lock()
            .ok()
            .map(|d| Arc::clone(&d))
            .unwrap_or_else(|| Arc::new(BoxDefs::default()))
    }

    /// Freeze display faces/α/pose cache for this client frame (once; before Grab/eye).
    ///
    /// Also refreshes [`Self::user_root_pose`] cache so Desktop intent/highlight/render
    /// and XR floor share one lookup for the frame.
    pub fn begin_display_frame(&self) {
        self.epoch.begin_display_frame(std::time::Instant::now());
        let id = self.local_user_root();
        let eye = self.compute_user_root_pose_for(id);
        if let Ok(mut slot) = self.eye_pose_cache.lock() {
            // Presence may have raced during compute — publish only if id still matches.
            if self.local_user_root() == id {
                *slot = Some((id, eye));
            } else {
                *slot = None;
            }
        }
    }

    /// Display TRS from the **frozen** display frame (same α / faces as GPU; x0091).
    ///
    /// Color channels stay from `wire`. Missing cache row → `wire` unchanged.
    /// Call [`Self::begin_display_frame`] (or ensure via sync) before Grab/draw/eye.
    /// Owned entities (x00ab) prefer prediction override when present.
    pub fn display_pose_for(&self, entity_id: u32, wire: EntityPose) -> EntityPose {
        self.display_pose_for_draw(entity_id, wire).0
    }

    /// Like [`Self::display_pose_for`], plus whether the pose is a local-prediction
    /// override (draw must use `model_override` in the same decision).
    ///
    /// Priority: owned Grab prediction (x00ab) → PendingLocalOps (x00e6) → Epoch display.
    pub fn display_pose_for_draw(&self, entity_id: u32, wire: EntityPose) -> (EntityPose, bool) {
        if let Ok(owned) = self.owned_prediction.lock() {
            if let Some(p) = owned.display_override(entity_id) {
                return (
                    EntityPose {
                        x: p.x,
                        y: p.y,
                        z: p.z,
                        qx: p.qx,
                        qy: p.qy,
                        qz: p.qz,
                        qw: p.qw,
                        sx: wire.sx,
                        sy: wire.sy,
                        sz: wire.sz,
                        r: wire.r,
                        g: wire.g,
                        b: wire.b,
                        a: wire.a,
                    },
                    true,
                );
            }
        }
        if self.pending_local.any_pending() {
            if let Some(p) = self.pending_local.display_override(entity_id) {
                return (
                    EntityPose {
                        x: p.x,
                        y: p.y,
                        z: p.z,
                        qx: p.qx,
                        qy: p.qy,
                        qz: p.qz,
                        qw: p.qw,
                        sx: wire.sx,
                        sy: wire.sy,
                        sz: wire.sz,
                        r: wire.r,
                        g: wire.g,
                        b: wire.b,
                        a: wire.a,
                    },
                    true,
                );
            }
        }
        let pose = self
            .epoch
            .with_display_frame(std::time::Instant::now(), |frame| {
                frame
                    .pose_for_entity(entity_id)
                    .map(|out| entity_pose_from_gpu_row(out, wire))
                    .unwrap_or(wire)
            })
            .unwrap_or(wire);
        (pose, false)
    }

    /// Begin local Grab hold in the prediction tracker (Desktop Grab start).
    /// `false` if pending reject — Desktop must not set `held_grab` / Intent GRAB.
    ///
    /// x00f1: also mirrors into [`Self::pending_local`] (Published 非汚染の一般器).
    pub fn begin_held_grab(
        &self,
        entity_id: u32,
        pose: crate::owned_prediction::PredictionPose,
    ) -> bool {
        let Ok(mut owned) = self.owned_prediction.lock() else {
            return false;
        };
        let min_seq = self
            .last_intent_seq
            .load(Ordering::Acquire)
            .saturating_add(1);
        if !owned.begin_held_with_min_seq(entity_id, pose, Some(min_seq)) {
            return false;
        }
        self.has_held_grab.store(true, Ordering::Release);
        drop(owned);
        self.pending_local.push_pose(entity_id, pose);
        true
    }

    /// Atomically read host-confirm for `entity_id` and clear the hold (#565).
    /// Avoids double-locking `owned_prediction` and closes any TOCTOU window with Applied Frame reject.
    pub fn take_held_grab_host_confirmed(&self, entity_id: u32) -> bool {
        let (confirmed, cleared_id) = self
            .owned_prediction
            .lock()
            .ok()
            .map(|mut owned| {
                let confirmed = owned.is_host_confirmed_for(entity_id);
                let id = owned.held_entity;
                owned.set_held(None);
                self.has_held_grab.store(false, Ordering::Release);
                (confirmed, id)
            })
            .unwrap_or((false, None));
        if let Some(id) = cleared_id {
            self.pending_local.clear(id);
        }
        confirmed
    }

    /// Drop prediction hold immediately (button release / dash). Keeps pending reject latch.
    pub fn clear_held_grab_prediction(&self) {
        let cleared_id = self.owned_prediction.lock().ok().and_then(|mut owned| {
            let id = owned.held_entity;
            owned.set_held(None);
            self.has_held_grab.store(false, Ordering::Release);
            id
        });
        if let Some(id) = cleared_id {
            self.pending_local.clear(id);
        }
    }

    /// Push local Grab prediction only (every input tick). Does **not** reconcile —
    /// authority Snap/Keep runs on Applied Frame via [`Self::reconcile_held_on_authority`].
    ///
    /// Lock order: `owned_prediction` only (never acquire `world` under this lock).
    /// While `grab_rejected` is pending, updates are ignored (no hold resurrection).
    /// x00f1: mirrors pose into [`Self::pending_local`].
    pub fn predict_held_grab(
        &self,
        held_entity: Option<u32>,
        predicted_held: Option<crate::owned_prediction::PredictionPose>,
    ) {
        let Ok(mut owned) = self.owned_prediction.lock() else {
            return;
        };
        if owned.has_pending_reject() {
            return;
        }
        match (held_entity, predicted_held) {
            (Some(id), Some(pose)) => {
                // Only mirror when owned actually accepted the pose (x00f1 review).
                if owned.predict_held(id, pose) {
                    drop(owned);
                    self.pending_local.push_pose(id, pose);
                }
            }
            (None, _) => {
                let prev = owned.held_entity;
                owned.set_held(None);
                self.has_held_grab.store(false, Ordering::Release);
                drop(owned);
                if let Some(id) = prev {
                    self.pending_local.clear(id);
                }
            }
            (Some(_), None) => {}
        }
    }

    /// Lock-free hint of whether a local Grab hold is active (#558).
    pub fn has_held_grab(&self) -> bool {
        self.has_held_grab.load(Ordering::Acquire)
    }

    /// Wire `Entity.holder` value for our local Presence slot, or `None` when unset/out of range (#558).
    pub fn local_entity_holder(&self) -> Option<u32> {
        entity_holder_for_user_root(self.local_user_root())
    }

    /// Queue a Grab-release `POS_{X,Y,Z}` Scene Store commit when displacement exceeds epsilon (#565).
    pub fn queue_grab_release_commit(
        &self,
        entity_id: u32,
        start_xyz: [f64; 3],
        end_xyz: [f64; 3],
    ) {
        if let Ok(mut q) = self.grab_release_commits.lock() {
            queue_grab_release_commit_into(&mut q, entity_id, start_xyz, end_xyz);
        }
    }

    /// Drain queued Grab-release `POS_{X,Y,Z}` commits except any currently active Grab entity (#565).
    pub fn drain_grab_release_commits_except(
        &self,
        active_grab_entity_id: u32,
    ) -> Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit> {
        let Ok(mut q) = self.grab_release_commits.lock() else {
            return Vec::new();
        };
        drain_grab_release_commits_except_in(&mut q, active_grab_entity_id)
    }

    /// Update cached Room-frame `acked_intent_seq[local_slot]` on every Applied Frame (#565).
    pub fn note_room_acked_intent_seq(&self, acked_intent_seq: &[u64]) {
        if acked_intent_seq.is_empty() {
            return;
        }
        let Some(slot) = self
            .local_entity_holder()
            .and_then(alchemy_protocol::entity_holder_slot)
        else {
            return;
        };
        if let Some(&seq) = acked_intent_seq.get(usize::from(slot)) {
            self.last_acked_intent_seq.store(seq, Ordering::Release);
        }
    }

    /// Record the first published Grab `InputEvent.intent_seq` for the active hold (#565).
    /// Lock-free early return when no local Grab is active.
    pub fn note_grab_intent_seq(&self, entity_id: u32, intent_seq: u64) {
        if !self.has_held_grab() {
            return;
        }
        if let Ok(mut owned) = self.owned_prediction.lock() {
            owned.note_grab_intent_seq(entity_id, intent_seq);
        }
    }

    /// Reconcile held Grab against one kinematic authority sample (Applied Frame).
    ///
    /// Missing `held_id` in `authority` → force reject (despawn / gap).
    /// `entity_holders` carries the snapshot of [`WorldView::entity_holders`] from the same
    /// Applied Frame so `owned_prediction` never needs nested locking or pre-lock TOCTOU hints;
    /// `frame_tick` deduplicates multi-cell merges within a single net tick (#558);
    /// `acked_intent_seq` carries `RenderFrame.acked_intent_seq` so pre-regrab frames cannot
    /// confirm or prematurely Snap a freshly started hold (#565).
    /// x00f1: keeps [`Self::pending_local`] in sync (Snap/reject clears; Keep/Blend updates).
    pub fn reconcile_held_on_authority(
        &self,
        authority: &std::collections::HashMap<u32, crate::epoch_mirror::KinematicPose>,
        entity_holders: &std::collections::HashMap<u32, u32>,
        frame_tick: Option<u64>,
        acked_intent_seq: &[u64],
    ) {
        let local_holder = self.local_entity_holder();
        let local_acked_seq = resolve_local_acked_intent_seq(
            acked_intent_seq,
            self.last_acked_intent_seq.load(Ordering::Acquire),
            local_holder,
        );
        let action = {
            let Ok(mut owned) = self.owned_prediction.lock() else {
                return;
            };
            let act = reconcile_held_step(
                &mut owned,
                authority,
                entity_holders,
                local_holder,
                frame_tick,
                local_acked_seq,
            );
            if owned.held_entity.is_none() {
                self.has_held_grab.store(false, Ordering::Release);
            }
            act
        };
        apply_pending_local_reconcile_action(&self.pending_local, action);
    }

    /// Wire Curr for a specific `user_root` id (unset → default eye). Not for draw/Grab/view.
    fn user_root_wire_pose_for(&self, id: u32) -> EntityPose {
        if id == LOCAL_USER_ROOT_UNSET {
            return default_eye_pose();
        }
        self.world
            .lock()
            .ok()
            .and_then(|w| w.entities.get(&id).copied())
            .unwrap_or_else(default_eye_pose)
    }

    /// FPS / loco / XR-floor **eye** TRS from the frozen display snap (x0092).
    ///
    /// Viewpoint anchor remains `local_user_root` (FPS). TPS / Live camera are out of scope.
    /// Prefer after [`Self::begin_display_frame`] (fills cache). Mid-frame callers reuse that
    /// cache when the cached id still matches, else recompute.
    pub fn user_root_pose(&self) -> EntityPose {
        let id = self.local_user_root();
        if let Ok(slot) = self.eye_pose_cache.lock() {
            if let Some(pose) = eye_cache_hit(*slot, id) {
                return pose;
            }
        }
        self.compute_user_root_pose_for(id)
    }

    fn compute_user_root_pose_for(&self, id: u32) -> EntityPose {
        let wire = self.user_root_wire_pose_for(id);
        self.epoch
            .with_display_frame(std::time::Instant::now(), |frame| {
                resolve_user_root_display_pose(id, wire, Some(frame))
            })
            .unwrap_or_else(|| resolve_user_root_display_pose(id, wire, None))
    }

    /// Grabbable boxes with display TRS (hit aligned to draw; owned Grab uses prediction).
    pub fn grabbable_display_poses(&self) -> (Vec<(u32, EntityPose)>, Arc<BoxDefs>) {
        let defs = self.box_defs_snapshot();
        // Snapshot wires under `world`, then resolve display without holding `world`.
        let wires: Vec<(u32, EntityPose)> = self
            .world
            .lock()
            .ok()
            .map(|w| {
                w.entities
                    .iter()
                    .filter(|(id, _)| defs.grabbable.contains(*id))
                    .map(|(&id, &wire)| (id, wire))
                    .collect()
            })
            .unwrap_or_default();
        let boxes = wires
            .into_iter()
            .map(|(id, wire)| (id, self.display_pose_for(id, wire)))
            .collect();
        (boxes, defs)
    }

    pub fn mesh_entity_id(&self) -> u32 {
        self.mesh_entity_id.load(Ordering::Relaxed)
    }

    pub fn apply_manifest_defs(
        &self,
        grabbable: HashSet<u32>,
        half_extents: HashMap<u32, f32>,
        mesh_id: u32,
    ) {
        if let Ok(mut slot) = self.box_defs.lock() {
            *slot = Arc::new(BoxDefs {
                grabbable,
                half_extents,
            });
        }
        self.mesh_entity_id.store(mesh_id, Ordering::Relaxed);
    }

    /// Non-destructively seed newly seen Manifest entries into [`Self::scene_store`] (S2).
    ///
    /// Existing live nodes (and any live-edited sparse properties / components /
    /// `pending_edits`) are preserved across same-generation Manifest refreshes;
    /// full resets happen only in [`Self::reset_scene_store_mirror`] on room leave
    /// or host generation change.
    pub fn seed_scene_store_from_manifest(&self, entries: &[alchemy_protocol::SceneEntry]) {
        use alchemy_protocol::edit_field_id;
        use alchemy_shared_sim::{
            lookup_field_spec, scene_entry_color_rgba, CrdtOp, OpTimestamp, PropValue,
        };

        // Fast-path: skip cloning the entire SceneStore when all entries are already seeded.
        let current = self.scene_store.load();
        if entries.iter().all(|e| current.contains(e.entity_id)) {
            return;
        }
        drop(current);

        let blake3_spec = lookup_field_spec(edit_field_id::BLAKE3);
        self.scene_store.update_if_changed(|store| {
            let mut changed = false;
            for e in entries {
                if store.contains(e.entity_id) {
                    continue;
                }
                let parent = (e.parent_entity_id != 0).then_some(e.parent_entity_id);
                if !store.seed_node(e.entity_id, parent) {
                    continue;
                }
                changed = true;
                let ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 0);
                let _ = store.apply_sparse(CrdtOp::SetProperty {
                    ts,
                    node: e.entity_id,
                    prop_key: edit_field_id::FLAGS,
                    value: PropValue::U32(e.flags),
                });
                let _ = store.apply_sparse(CrdtOp::SetProperty {
                    ts,
                    node: e.entity_id,
                    prop_key: edit_field_id::COLOR_RGBA,
                    value: PropValue::F32x4(scene_entry_color_rgba(e).into()),
                });
                if let Some(value) =
                    blake3_spec.and_then(|spec| spec.decode_and_validate(e.blake3.as_bytes()))
                {
                    let _ = store.apply_sparse(CrdtOp::SetProperty {
                        ts,
                        node: e.entity_id,
                        prop_key: edit_field_id::BLAKE3,
                        value,
                    });
                }
                if e.half_extent.is_finite() && e.half_extent > 0.0 {
                    let _ = store.apply_sparse(CrdtOp::SetProperty {
                        ts,
                        node: e.entity_id,
                        prop_key: edit_field_id::HALF_EXTENT,
                        value: PropValue::F32(e.half_extent),
                    });
                }
            }
            changed
        });
    }

    /// Atomically apply Manifest fallback definitions merged with the live `SceneStore`
    /// projection so same-generation Manifest refreshes never flicker unsaved duplicates
    /// or transiently revive trashed entities (S12).
    pub fn apply_manifest_and_sync_render_defs(
        &self,
        grabbable: HashSet<u32>,
        half_extents: HashMap<u32, f32>,
        scene_meshes: Vec<(u32, String)>,
        mesh_id: u32,
    ) {
        let mut next_defs = BoxDefs {
            grabbable,
            half_extents,
        };
        let mut next_meshes = scene_meshes;
        // Lock order: `box_defs` -> `scene_meshes` (consistent with `sync_render_defs_from_scene_store`).
        let (Ok(mut box_slot), Ok(mut mesh_slot)) =
            (self.box_defs.lock(), self.scene_meshes.lock())
        else {
            return;
        };
        let store = self.scene_store.load();
        let first_mesh =
            project_render_defs_from_scene_store(&store, &mut next_defs, &mut next_meshes);
        let next_mesh_id = if next_meshes.iter().any(|(id, _)| *id == mesh_id) {
            mesh_id
        } else {
            first_mesh.unwrap_or(0)
        };
        *box_slot = Arc::new(next_defs);
        *mesh_slot = next_meshes;
        self.mesh_entity_id.store(next_mesh_id, Ordering::Relaxed);
    }

    /// Project sparse `SceneStore` shape / mesh / grab definitions into `box_defs` and
    /// `scene_meshes` atomically so Late Join (`RoomSnapshot`) and live `EditCommit`
    /// preserve unsaved duplicates and drop trashed or recycled entities (S12).
    pub fn sync_render_defs_from_scene_store(&self) {
        // Lock order: `box_defs` -> `scene_meshes` (serialized across manifest/frame/edit threads).
        let (Ok(mut box_slot), Ok(mut mesh_slot)) =
            (self.box_defs.lock(), self.scene_meshes.lock())
        else {
            return;
        };
        let store = self.scene_store.load();
        let mut next_defs = (**box_slot).clone();
        let mut next_meshes = mesh_slot.clone();
        let first_mesh =
            project_render_defs_from_scene_store(&store, &mut next_defs, &mut next_meshes);
        let cur_mid = self.mesh_entity_id.load(Ordering::Relaxed);
        let next_mesh_id = if cur_mid != 0 && next_meshes.iter().any(|(id, _)| *id == cur_mid) {
            cur_mid
        } else {
            first_mesh.unwrap_or(0)
        };
        *box_slot = Arc::new(next_defs);
        *mesh_slot = next_meshes;
        self.mesh_entity_id.store(next_mesh_id, Ordering::Relaxed);
    }

    /// Clear [`Self::scene_store`], [`Self::pending_edits`], and [`Self::undo_stack`] on room leave or host generation switch.
    pub fn reset_scene_store_mirror(&self) {
        self.scene_store
            .publish(alchemy_shared_sim::SceneStore::new());
        if let Ok(mut pending) = self.pending_edits.lock() {
            pending.clear();
        }
        if let Ok(mut undo) = self.undo_stack.lock() {
            undo.clear();
        }
        if let Ok(mut status) = self.undo_status.lock() {
            *status = None;
        }
        if let Ok(mut reqs) = self.undo_requests.lock() {
            reqs.clear();
        }
        if let Ok(mut reqs) = self.duplicate_requests.lock() {
            reqs.clear();
        }
        if let Ok(mut cmds) = self.spatial_lens_commands.lock() {
            cmds.clear();
        }
        if let Ok(mut ov) = self.volatile_visual_overrides.lock() {
            ov.clear();
        }
        if let Ok(mut ops) = self.pending_light_attach_ops.lock() {
            ops.clear();
        }
    }

    /// Local actor id hashed from the active Room Token `sub`, or `0` if not signed in.
    pub fn local_actor_id(&self) -> u64 {
        self.auth
            .lock()
            .ok()
            .and_then(|g| {
                g.local_sub
                    .as_deref()
                    .map(alchemy_shared_sim::actor_id_from_sub)
            })
            .unwrap_or(0)
    }

    /// True when `entity_id` currently has an active SoftLease held by a **remote** peer (S10).
    pub fn is_peer_soft_leased(&self, entity_id: u32) -> bool {
        let local_actor = self.local_actor_id();
        self.soft_lease_hints
            .lock()
            .ok()
            .and_then(|mut t| t.holder_of(entity_id, std::time::Instant::now()))
            .is_some_and(|holder| local_actor == 0 || holder != local_actor)
    }

    /// Replace scene mesh list used by Inventory put-back (x006e).
    pub fn set_scene_meshes(&self, meshes: Vec<(u32, String)>) {
        if let Ok(mut slot) = self.scene_meshes.lock() {
            *slot = meshes;
        }
    }

    /// Snapshot of Manifest mesh entries `(entity_id, blake3)`.
    pub fn scene_meshes(&self) -> Vec<(u32, String)> {
        self.scene_meshes
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Mirror duplicated entity render definitions (`box_defs` / `scene_meshes`) from
    /// an accepted `EditDuplicate` remap table so new clones render and grab immediately (S11).
    pub fn mirror_duplicate_render_defs(&self, entity_map: &[(u32, u32)]) {
        if entity_map.is_empty() {
            return;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            let mut next = (**slot).clone();
            let mut changed = false;
            for &(old_id, new_id) in entity_map {
                if old_id == 0 || new_id == 0 {
                    continue;
                }
                if let Some(&he) = next.half_extents.get(&old_id) {
                    next.half_extents.insert(new_id, he);
                    changed = true;
                }
                if next.grabbable.contains(&old_id) {
                    next.grabbable.insert(new_id);
                    changed = true;
                }
            }
            if changed {
                *slot = Arc::new(next);
            }
        }
        if let Ok(mut meshes) = self.scene_meshes.lock() {
            let mut to_add: Vec<(u32, String)> = Vec::new();
            for &(old_id, new_id) in entity_map {
                if old_id == 0
                    || new_id == 0
                    || meshes.iter().any(|(id, _)| *id == new_id)
                    || to_add.iter().any(|(id, _)| *id == new_id)
                {
                    continue;
                }
                if let Some((_, blake3)) = meshes.iter().find(|(id, _)| *id == old_id) {
                    to_add.push((new_id, blake3.clone()));
                }
            }
            meshes.extend(to_add);
        }
    }

    /// Mirror render definitions (`box_defs`) for an accepted `EditCreateNode` (S13).
    pub fn mirror_created_node_render_def(&self, entity_id: u32, half_extent: f32, flags: u32) {
        if entity_id == 0 || !(half_extent.is_finite() && half_extent > 0.0) {
            return;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            let mut next = (**slot).clone();
            next.half_extents.insert(entity_id, half_extent);
            if alchemy_protocol::scene_entry_grabbable(flags) {
                next.grabbable.insert(entity_id);
            }
            *slot = Arc::new(next);
        }
    }

    /// Mirror render definitions (`box_defs` / `scene_meshes`) for an accepted `EditSpawnPrefab` (S13).
    pub fn mirror_spawn_prefab_render_defs(&self, p: &alchemy_protocol::EditSpawnPrefab) {
        let remap: HashMap<u32, u32> = p
            .entity_remap
            .iter()
            .map(|m| (m.old_entity_id, m.new_entity_id))
            .collect();
        if remap.is_empty() {
            return;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            let mut next = (**slot).clone();
            let mut changed = false;
            for n in &p.nodes {
                let Some(&new_id) = remap.get(&n.local_entity_id) else {
                    continue;
                };
                if new_id == 0 || !n.blake3.is_empty() {
                    continue;
                }
                let mut he = 0.0f32;
                let mut flags = 0u32;
                for prop in &n.props {
                    match (prop.prop_key, prop.value.as_ref()) {
                        (
                            alchemy_protocol::edit_field_id::HALF_EXTENT,
                            Some(alchemy_protocol::prefab_spawn_prop::Value::F32Val(v)),
                        ) => he = *v,
                        (
                            alchemy_protocol::edit_field_id::FLAGS,
                            Some(alchemy_protocol::prefab_spawn_prop::Value::U32Val(v)),
                        ) => flags = *v,
                        _ => {}
                    }
                }
                if he.is_finite() && he > 0.0 {
                    next.half_extents.insert(new_id, he);
                    if alchemy_protocol::scene_entry_grabbable(flags) {
                        next.grabbable.insert(new_id);
                    }
                    changed = true;
                }
            }
            if changed {
                *slot = Arc::new(next);
            }
        }
        if let Ok(mut meshes) = self.scene_meshes.lock() {
            for n in &p.nodes {
                if n.blake3.len() != 64 {
                    continue;
                }
                let Some(&new_id) = remap.get(&n.local_entity_id) else {
                    continue;
                };
                if new_id != 0 && !meshes.iter().any(|(id, _)| *id == new_id) {
                    meshes.push((new_id, n.blake3.to_ascii_lowercase()));
                }
            }
        }
    }

    /// Host Frame / Presence / Manifest accepted — keepalive for Live stall UX (x007c).
    pub fn note_host_alive(&self) {
        if let Ok(mut slot) = self.last_host_alive_at.lock() {
            *slot = Some(Instant::now());
        }
    }

    /// Instant of last [`Self::note_host_alive`], if any.
    pub fn last_host_alive_at(&self) -> Option<Instant> {
        self.last_host_alive_at.lock().ok().and_then(|g| *g)
    }

    /// Desktop → XR: publish Drive rows + inventory status (x007f).
    ///
    /// `put_back_ok`: `Some` only for put_back outcomes so XR can wait on revision + flag
    /// without parsing status text (x00ce). `put_back_correlation` echoes the peer token.
    /// Returns `false` when the mirror lock is poisoned (caller may keep correlation).
    pub fn publish_inventory_mirror(
        &self,
        nodes: Vec<(String, String, String)>,
        status: String,
        put_back_ok: Option<bool>,
        put_back_correlation: Option<u64>,
    ) -> bool {
        let Ok(mut m) = self.inventory_mirror.lock() else {
            log::warn!("inventory_mirror lock poisoned — XR list not updated");
            return false;
        };
        m.nodes = nodes;
        m.status = status;
        m.last_put_back_ok = put_back_ok;
        m.last_put_back_correlation = if put_back_ok.is_some() {
            put_back_correlation
        } else {
            None
        };
        m.revision = m.revision.saturating_add(1);
        true
    }

    /// Desktop → XR: publish Worlds catalog rows + status (x0124).
    pub fn publish_worlds_mirror(
        &self,
        rooms: Vec<(String, String, String, String)>,
        status: String,
    ) -> bool {
        let Ok(mut m) = self.worlds_mirror.lock() else {
            log::warn!("worlds_mirror lock poisoned — XR catalog not updated");
            return false;
        };
        m.rooms = rooms;
        m.status = status;
        m.revision = m.revision.saturating_add(1);
        true
    }

    /// Current Zenoh `wire_cap` after join (x004e).
    pub fn wire_cap(&self) -> Option<Arc<str>> {
        self.wire_cap.lock().ok().and_then(|g| g.clone())
    }

    /// Current Room AEAD key after join (x0069).
    pub fn room_key(&self) -> Option<Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>> {
        self.room_key.lock().ok().and_then(|g| g.clone())
    }

    /// Current Room key epoch after join (x007e).
    pub fn room_key_epoch(&self) -> u64 {
        self.room_key_epoch.load(Ordering::SeqCst)
    }

    pub fn set_room_key_epoch(&self, epoch: u64) {
        self.room_key_epoch.store(epoch, Ordering::SeqCst);
    }

    pub fn key_stale(&self) -> bool {
        self.key_stale.load(Ordering::SeqCst)
    }

    pub fn set_key_stale(&self, stale: bool) {
        self.key_stale.store(stale, Ordering::SeqCst);
    }

    /// Token **refresh** path (x00d5): `live+1` stashes pending AEAD for dual-open;
    /// hard KeyStale when already stale, grace later fails, or epoch gap `> 1`.
    ///
    /// Includes `0 → 1`. Join/Rejoin use [`Self::commit_room_aead`] for first install.
    pub fn note_room_aead_from_refresh(
        &self,
        room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
        epoch: u64,
    ) -> bool {
        let prev = self.room_key_epoch();
        match refresh_aead_action(prev, epoch, self.key_stale()) {
            RefreshAeadAction::Commit => {
                self.commit_room_aead(room_key, epoch);
                false
            }
            RefreshAeadAction::PreparePending => {
                self.stash_pending_room_aead(room_key, epoch);
                self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
                false
            }
            RefreshAeadAction::KeyStale => {
                if !self.key_stale() {
                    self.enter_key_stale(prev, epoch);
                }
                let _ = room_key;
                self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
                true
            }
            RefreshAeadAction::IgnoreBackward => {
                log::warn!(
                    "room_key_epoch Token went backwards ({prev} → {epoch}); keeping live AEAD"
                );
                let _ = room_key;
                false
            }
            RefreshAeadAction::IgnoreWhileStale => {
                let _ = room_key;
                self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
                true
            }
        }
    }

    /// Stash next key for seamless dual-open (x00d5). Live AEAD unchanged.
    fn stash_pending_room_aead(
        &self,
        room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
        epoch: u64,
    ) {
        let key = Arc::new(room_key);
        let Ok(mut slot) = self.pending_room_aead.lock() else {
            log::warn!("stash_pending_room_aead: mutex poisoned");
            return;
        };
        let renew = slot.as_ref().map(|p| p.epoch != epoch).unwrap_or(true);
        if renew {
            let deadline = Instant::now() + PENDING_ROOM_AEAD_GRACE;
            log::info!(
                "room_key_epoch advanced {} → {epoch} (pending AEAD; dual-open until Manifest)",
                self.room_key_epoch()
            );
            *slot = Some(PendingRoomAead {
                key,
                epoch,
                deadline,
            });
        } else if let Some(pending) = slot.as_mut() {
            // Same pending epoch — refresh key Arc + extend grace.
            pending.key = key;
            pending.deadline = Instant::now() + PENDING_ROOM_AEAD_GRACE;
        }
    }

    /// Join / Rejoin / first install / same-epoch soft-TTL sync: set live `(key, epoch)`.
    ///
    /// Clears pending only when it is not ahead of `epoch` (a delayed same-epoch `Commit`
    /// must not wipe a newer seamless stash · x00d5).
    /// `bus_generation` bumps only when the live epoch changes (not same-epoch soft-TTL).
    pub fn commit_room_aead(
        &self,
        room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
        epoch: u64,
    ) {
        let Ok(mut key_guard) = self.room_key.lock() else {
            log::warn!("commit_room_aead: room_key Mutex poisoned; refusing epoch-only update");
            return;
        };
        let prev_epoch = self.room_key_epoch();
        *key_guard = Some(Arc::new(room_key));
        self.set_room_key_epoch(epoch);
        if let Ok(mut pending) = self.pending_room_aead.lock() {
            clear_pending_unless_newer(&mut pending, epoch);
        }
        drop(key_guard);
        self.set_key_stale(false);
        if prev_epoch != epoch {
            self.bump_bus_generation();
        }
        self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
    }

    /// Manifest Accept opened with pending epoch → live←pending under
    /// `room_key` → `pending` lock order (matches [`Self::leave_room_local`]; x00d5).
    ///
    /// Pending is cleared only after live is updated. Refuse if Leave already cleared
    /// live key or the room bus is down.
    pub fn try_commit_pending_room_aead(&self, opened_epoch: u64) -> bool {
        let bus_started = self.room_bus_started.load(Ordering::SeqCst);
        let Ok(mut key_guard) = self.room_key.lock() else {
            log::warn!("try_commit_pending_room_aead: room_key poisoned; pending kept");
            return false;
        };
        let Ok(mut pending_guard) = self.pending_room_aead.lock() else {
            return false;
        };
        let Some((_key, epoch)) = commit_pending_into_live(
            &mut key_guard,
            &mut pending_guard,
            opened_epoch,
            bus_started,
        ) else {
            return false;
        };
        self.set_room_key_epoch(epoch);
        drop(pending_guard);
        drop(key_guard);
        self.set_key_stale(false);
        self.bump_bus_generation();
        self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
        log::info!("pending room AEAD committed epoch={epoch} (seamless; bus_generation bumped)");
        true
    }

    /// Grace deadline exceeded or hard fail → KeyStale overlay (x00d5).
    pub fn enter_key_stale(&self, prev_epoch: u64, token_epoch: u64) {
        if let Ok(mut pending) = self.pending_room_aead.lock() {
            *pending = None;
        }
        self.set_key_stale(true);
        self.bump_remount_generation();
        self.bump_bus_generation();
        log::info!("room_key_epoch {prev_epoch} → {token_epoch} (KeyStale; Rejoin required)");
    }

    /// Poll pending grace; returns true when hard KeyStale was entered this call.
    ///
    /// Deadline check and pending clear run under the **same** pending lock so a concurrent
    /// [`Self::try_commit_pending_room_aead`] cannot commit then be overwritten by KeyStale.
    pub fn poll_pending_room_aead_grace(&self) -> bool {
        if self.key_stale() {
            return false;
        }
        let Ok(mut slot) = self.pending_room_aead.lock() else {
            return false;
        };
        let prev = self.room_key_epoch();
        let Some(epoch) = take_pending_if_grace_expired(&mut slot, Instant::now()) else {
            return false;
        };
        drop(slot);
        self.set_key_stale(true);
        self.bump_remount_generation();
        self.bump_bus_generation();
        log::info!("room_key_epoch {prev} → {epoch} (KeyStale; pending grace expired)");
        true
    }

    pub fn bump_bus_generation(&self) {
        self.bus_generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn bus_generation(&self) -> u64 {
        self.bus_generation.load(Ordering::SeqCst)
    }

    /// Pending epoch while seamless switch is in flight (`None` if idle).
    pub fn pending_room_aead_epoch(&self) -> Option<u64> {
        self.pending_room_aead
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|p| p.epoch))
    }

    /// Snapshot live `(room_key, epoch)` under one `room_key` lock (x007e wire boundary).
    pub fn live_room_aead(
        &self,
    ) -> Option<(Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>, u64)> {
        let Ok(guard) = self.room_key.lock() else {
            return None;
        };
        let key = guard.as_ref()?.clone();
        // Writers of the pair hold this mutex when updating epoch (`commit_room_aead`).
        let epoch = self.room_key_epoch.load(Ordering::SeqCst);
        Some((key, epoch))
    }

    /// Dual-open view: pending as current (if any), live as prev (x00d5).
    /// Returns `(current_key, current_epoch, prev, bus_generation)`.
    pub fn room_aead_open_view(&self) -> Option<RoomAeadOpenView> {
        let gen = self.bus_generation();
        let live = self.live_room_aead()?;
        let Ok(pending_guard) = self.pending_room_aead.lock() else {
            return Some((live.0, live.1, None, gen));
        };
        if let Some(pending) = pending_guard.as_ref() {
            let current_key = Arc::clone(&pending.key);
            let current_epoch = pending.epoch;
            let prev = Some(live);
            Some((current_key, current_epoch, prev, gen))
        } else {
            Some((live.0, live.1, None, gen))
        }
    }

    /// Seal key: pending if set, else live (x00d5). Returns `(key, epoch, bus_generation)`.
    pub fn room_aead_seal_view(
        &self,
    ) -> Option<(
        Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>,
        u64,
        u64,
    )> {
        let gen = self.bus_generation();
        let Ok(pending_guard) = self.pending_room_aead.lock() else {
            let (key, epoch) = self.live_room_aead()?;
            return Some((key, epoch, gen));
        };
        if let Some(pending) = pending_guard.as_ref() {
            Some((Arc::clone(&pending.key), pending.epoch, gen))
        } else {
            drop(pending_guard);
            let (key, epoch) = self.live_room_aead()?;
            Some((key, epoch, gen))
        }
    }

    /// Schedule the next guest epoch probe (Token re-fetch while joined).
    pub fn schedule_room_key_epoch_probe(&self, after: Duration) {
        if let Ok(mut slot) = self.room_key_epoch_probe_at.lock() {
            *slot = Some(Instant::now() + after);
        }
    }

    pub fn room_key_epoch_probe_due(&self, now: Instant) -> bool {
        self.room_key_epoch_probe_at
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some_and(|t| now >= t)
    }

    /// AEAD open failed while joined — nudge Token refresh so KeyStale can fire before FRAME_STALL.
    ///
    /// Not epoch-tagged: corrupt / kind-mismatch envelopes also refresh at most every 2s.
    /// Acceptable world load under rare wire errors; steady abuse still hits KeyStale or Leave.
    pub fn nudge_room_token_refresh_after_aead_fail(&self) {
        if self.key_stale() || !self.auth.lock().ok().is_some_and(|g| g.is_joined()) {
            return;
        }
        let Ok(mut slot) = self.aead_key_refresh_nudge_at.lock() else {
            return;
        };
        let now = Instant::now();
        if slot.is_some_and(|t| now.duration_since(t) < Duration::from_secs(2)) {
            return;
        }
        *slot = Some(now);
        drop(slot);
        self.force_room_token_refresh_soon();
    }

    pub fn leave_room_local(&self) {
        self.set_local_user_root(LOCAL_USER_ROOT_UNSET);
        self.last_intent_seq.store(0, Ordering::Release);
        self.last_acked_intent_seq
            .store(ACKED_INTENT_SEQ_UNSET, Ordering::Release);
        if let Ok(mut q) = self.grab_release_commits.lock() {
            q.clear();
        }
        if let Ok(mut owned) = self.owned_prediction.lock() {
            owned.reset_intent_seq_gate();
        }
        if let Ok(mut intent) = self.intent.lock() {
            *intent = MoveIntent {
                suppress: intent.suppress,
                ..Default::default()
            };
        }
        // Client-local yaw/pitch must not survive Leave → re-Join (#327).
        // Join/bind paths do not rewrite look (not on Zenoh); Leave clear is enough.
        reset_camera_look(&self.look);
        if let Ok(mut cap) = self.wire_cap.lock() {
            *cap = None;
        }
        // Lock order: room_key → pending (matches try_commit_pending_room_aead · x00d5).
        // Prefer nested clear; if room_key is poisoned still drop pending so stash cannot
        // outlive Leave.
        match self.room_key.lock() {
            Ok(mut key) => {
                *key = None;
                // Pair with key clear under the same lock (`live_room_aead` / commit).
                self.set_room_key_epoch(0);
                if let Ok(mut pending) = self.pending_room_aead.lock() {
                    *pending = None;
                }
            }
            Err(_) => {
                log::error!(
                    "leave_room_local: room_key Mutex poisoned; clearing pending without key lock"
                );
                self.set_room_key_epoch(0);
                if let Ok(mut pending) = self.pending_room_aead.lock() {
                    *pending = None;
                }
            }
        }
        if let Ok(mut probe) = self.room_key_epoch_probe_at.lock() {
            *probe = None;
        }
        if let Ok(mut nudge) = self.aead_key_refresh_nudge_at.lock() {
            *nudge = None;
        }
        self.set_key_stale(false);
        self.reset_scene_store_mirror();
        self.bump_bus_generation();
        // Callers must `session.close()` (see `leave_room` / `close_zenoh`); Drop alone is not
        // enough if any strong clone remains. This flag only gates re-attach on the next open/bind.
        self.room_bus_started
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.mtls_reopen_pending
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self.host_rotation_in_flight
            .store(false, std::sync::atomic::Ordering::SeqCst);
        // Lock order: auth → intent_session → pending (matches Token commit paths).
        if let Ok(mut auth) = self.auth.lock() {
            auth.clear_room();
            if let Ok(mut session) = self.intent_session.lock() {
                *session = None;
                if let Ok(mut pending) = self.pending_intent_session.lock() {
                    *pending = None;
                }
            }
            if let Ok(mut retry) = self.pending_retry.lock() {
                *retry = None;
            }
        }
        // Same lock order as Manifest apply (host_pub → manifest_gen_rev) so leave
        // cannot interleave with AcceptSameOrForward while watermark still set (x003a).
        match (self.host_pub.lock(), self.manifest_gen_rev.lock()) {
            (Ok(mut host_pub), Ok(mut gen_rev)) => {
                *host_pub = None;
                *gen_rev = None;
            }
            _ => log::error!("leave_room_local: host_pub/manifest_gen_rev lock poisoned"),
        }
        if let Ok(mut edit_rev) = self.last_edit_scene_rev.lock() {
            *edit_rev = None;
            if let Ok(mut chain_hash) = self.last_op_chain_hash.lock() {
                *chain_hash = [0u8; 32];
            }
        }
        if let Ok(mut pending) = self.pending_save_op_id.lock() {
            *pending = None;
        }
        if let Ok(mut save_st) = self.room_save_status.lock() {
            *save_st = None;
        }
        if let Ok(mut batch) = self.inventory_spawn_batch.lock() {
            // Keep generation monotonic so a stale Take out worker cannot ABA (#355).
            let generation = batch.generation.wrapping_add(1);
            *batch = InventorySpawnBatch {
                generation,
                abandoned: true,
                ..InventorySpawnBatch::default()
            };
        }
        if let Ok(mut seal) = self.last_world_seal.lock() {
            *seal = None;
        }
        if let Ok(mut slot) = self.presence_gen_rev.lock() {
            *slot = None;
        }
        if let Ok(mut peers) = self.presence_peer_subs.lock() {
            peers.clear();
        }
        if let Ok(mut peers) = self.presence_peer_sessions.lock() {
            peers.clear();
        }
        if let Ok(mut peers) = self.presence_peer_entities.lock() {
            peers.clear();
        }
        self.voice.on_room_left();
        if let Ok(mut world) = self.world.lock() {
            *world = WorldView::default();
        }
        if let Ok(mut alive) = self.last_host_alive_at.lock() {
            *alive = None;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            *slot = Arc::new(BoxDefs::default());
        }
        self.mesh_entity_id.store(0, Ordering::Relaxed);
        self.set_scene_meshes(Vec::new());
        // GPU unload is surface-owned; bump + clear remounted/status + empty shell under one lock (x007d).
        self.finish_leave_empty_shell();
        if let Ok(mut token) = self.liveliness.lock() {
            *token = None;
        }
        if let Ok(mut prev) = self.liveliness_prev.lock() {
            *prev = None;
        }
    }

    /// Host generation change: clear world + Presence watermark (x0023 / x003a).
    /// Also clears `last_world_seal` (same lifetime as `leave_room_local`) so a mid-reset
    /// failure cannot keep a prior generation's seal for PlaceRead (x006c).
    /// x003e: mint new Intent key into `pending_intent_session` only; live publisher keeps
    /// old key + old Token until Room Token for the new pub arrives, then **atomic** swap.
    ///
    /// GPU world mesh is intentionally left until the next remount GET completes (no empty-shell
    /// flash mid-session). In-flight remount jobs (mesh **and** `remounted_blake3` write-back)
    /// are discarded via [`Self::invalidate_remount_for_host_generation`].
    pub fn reset_for_host_generation(&self) {
        self.last_acked_intent_seq
            .store(ACKED_INTENT_SEQ_UNSET, Ordering::Release);
        if let Ok(mut q) = self.grab_release_commits.lock() {
            q.clear();
        }
        if let Ok(mut owned) = self.owned_prediction.lock() {
            owned.reset_intent_seq_gate();
        }
        if let Ok(mut world) = self.world.lock() {
            *world = WorldView::default();
        }
        if let Ok(mut alive) = self.last_host_alive_at.lock() {
            *alive = None;
        }
        if let Ok(mut slot) = self.box_defs.lock() {
            *slot = Arc::new(BoxDefs::default());
        }
        self.mesh_entity_id.store(0, Ordering::Relaxed);
        self.set_scene_meshes(Vec::new());
        self.reset_scene_store_mirror();
        self.invalidate_remount_for_host_generation();
        if let Ok(mut seal) = self.last_world_seal.lock() {
            *seal = None;
        }
        if let Ok(mut slot) = self.presence_gen_rev.lock() {
            *slot = None;
        }
        // S16: clear edit watermark + op_chain_hash on host generation rotation so the new host's
        // commits do not collide with the prior generation's scene_rev / chain tip.
        if let Ok(mut edit_rev) = self.last_edit_scene_rev.lock() {
            *edit_rev = None;
            if let Ok(mut hash_slot) = self.last_op_chain_hash.lock() {
                *hash_slot = [0u8; 32];
            }
        }
        // entity ids belong to the old host generation: until the new Presence maps them again,
        // an unmapped entity is a non-friend (fail-closed) rather than someone else's friend.
        if let Ok(mut peers) = self.presence_peer_entities.lock() {
            peers.clear();
        }

        let installed = self.try_install_pending_for_generation();
        // The pending Intent session now exists (or there is nothing to renew) and the Presence
        // watermark is cleared: both keep voice unarmed from here on, so the flag must not stay
        // up across the blocking Room Token request below (x0151).
        self.host_rotation_in_flight
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let Some((session_pub_b64, access)) = installed else {
            return;
        };

        let Some(access) = access else {
            log::warn!(
                "host generation: joined with live session but no access_token; pending kept, schedule retry"
            );
            self.note_pending_token_failure();
            return;
        };

        let (csr_pem, eph_key) = if zenoh_connect::should_request_world_mtls() {
            match zenoh_connect::EphemeralMtlsIdentity::generate() {
                Ok(eph) => (
                    Some(eph.csr_pem.clone()),
                    Some(eph.private_key_pem().to_string()),
                ),
                Err(err) => {
                    log::warn!("host generation CSR failed: {err:#}");
                    (None, None)
                }
            }
        } else {
            (None, None)
        };
        let world_url = self.get_world_url();
        let room_id = self.get_room_id();
        let refresh_host_inventory = self
            .auth
            .lock()
            .ok()
            .is_some_and(|g| g.host_room_token.is_some());
        match crate::world_token::fetch_room_token(
            &world_url,
            room_id.as_ref(),
            &access,
            &session_pub_b64,
            csr_pem.as_deref(),
            "guest",
        ) {
            Ok(guest) => {
                match zenoh_connect::apply_world_mtls_or_allocate(
                    guest.mtls.as_ref().map(|m| m.client_cert_pem.as_str()),
                    eph_key.as_deref(),
                    &guest.wire_cap,
                    "guest",
                    &guest.allocation_token,
                    guest
                        .mtls
                        .as_ref()
                        .map(|m| m.expires_at.as_str())
                        .filter(|s| !s.is_empty()),
                ) {
                    Ok(Some(id)) => {
                        self.mtls_reopen_pending
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                        log::info!(
                            "host generation mTLS cn={} soft_ttl={}s (mtls_reopen_pending)",
                            id.cn,
                            id.expires_in
                        );
                    }
                    Ok(None) => {}
                    Err(err) => log::warn!("host generation mTLS update failed: {err:#}"),
                }
                let local_sub = match crate::jwt_sub::sub_unverified(&guest.token) {
                    Ok(s) => s,
                    Err(err) => {
                        log::warn!(
                            "host generation Room Token: bad sub: {err:#}; schedule refresh retry"
                        );
                        if self.has_pending_intent_session_joined() {
                            self.note_pending_token_failure();
                        }
                        return;
                    }
                };
                if self.commit_pending_session_with_token(&session_pub_b64, guest, local_sub) {
                    log::info!(
                        "Room Token + Intent session swapped for new host generation (cnf aligned)"
                    );
                    if refresh_host_inventory {
                        if let Some(access) =
                            self.auth.lock().ok().and_then(|g| g.access_token.clone())
                        {
                            if let Err(err) =
                                crate::room::install_host_inventory_token(self, &access)
                            {
                                log::warn!("host inventory Token after generation failed: {err:#}");
                                if let Ok(mut gate) = self.auth.lock() {
                                    gate.set_host_room_token(None);
                                }
                            }
                        }
                    }
                } else {
                    log::warn!(
                        "host generation commit skipped (leave/newer pending); schedule retry if still joined"
                    );
                    if self.has_pending_intent_session_joined() {
                        self.note_pending_token_failure();
                    }
                }
            }
            Err(err) => {
                log::warn!(
                    "host generation Room Token sync fetch failed: {err:#}; keep old key, retry via refresh"
                );
                if self.has_pending_intent_session_joined() {
                    self.note_pending_token_failure();
                }
            }
        }
    }

    /// Install pending Intent key only while joined with a live session.
    /// Lock order: auth → intent_session → pending → pending_retry.
    /// Returns `(session_pub_b64, access_token)` or `None` if not eligible / lock failure.
    fn try_install_pending_for_generation(&self) -> Option<(String, Option<String>)> {
        let Ok(auth) = self.auth.lock() else {
            log::warn!("host generation: auth lock failed; skip pending install");
            return None;
        };
        let Ok(sess) = self.intent_session.lock() else {
            log::warn!("host generation: intent_session lock failed; skip pending install");
            return None;
        };
        let Ok(mut pending) = self.pending_intent_session.lock() else {
            log::warn!("host generation: pending lock failed; skip pending install");
            return None;
        };
        if !auth.is_joined() || sess.is_none() {
            return None;
        }
        let new_session = crate::intent_session::IntentSession::new();
        let session_pub_b64 = new_session.session_pub_b64();
        *pending = Some(new_session);
        if let Ok(mut retry) = self.pending_retry.lock() {
            *retry = None;
        }
        let access = auth.access_token.clone();
        // Defer epoch probe: pending suppresses fetch; a past-due probe_at must not pin
        // token_refresh_wait after pending clears. Drop lock order before probe mutex.
        drop(pending);
        drop(sess);
        drop(auth);
        self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
        log::info!("pending Intent session for host generation (live key unchanged until Token)");
        Some((session_pub_b64, access))
    }

    /// True when a host-generation Intent key awaits matching Room Token **and** still joined.
    /// Lock order: auth → intent_session → pending.
    pub fn has_pending_intent_session_joined(&self) -> bool {
        let Ok(auth) = self.auth.lock() else {
            return false;
        };
        if !auth.is_joined() {
            return false;
        }
        let Ok(_sess) = self.intent_session.lock() else {
            return false;
        };
        self.pending_intent_session
            .lock()
            .ok()
            .map(|p| p.is_some())
            .unwrap_or(false)
    }

    /// Pending session_pub while joined, else `None`. Lock order: auth → intent → pending.
    pub fn pending_session_pub_b64_if_joined(&self) -> Option<String> {
        let Ok(auth) = self.auth.lock() else {
            return None;
        };
        if !auth.is_joined() {
            return None;
        }
        let Ok(_sess) = self.intent_session.lock() else {
            return None;
        };
        let Ok(pending) = self.pending_intent_session.lock() else {
            return None;
        };
        pending.as_ref().map(|s| s.session_pub_b64())
    }

    /// Live session_pub while joined (no pending install). Lock order: auth → intent → pending.
    pub fn live_session_pub_b64_if_joined(&self) -> Option<String> {
        let Ok(auth) = self.auth.lock() else {
            return None;
        };
        if !auth.is_joined() {
            return None;
        }
        let Ok(sess) = self.intent_session.lock() else {
            return None;
        };
        let Ok(_pending) = self.pending_intent_session.lock() else {
            return None;
        };
        sess.as_ref().map(|s| s.session_pub_b64())
    }

    /// Drop orphan pending after leave (lock order: auth → intent → pending → retry).
    pub fn clear_pending_if_not_joined(&self) {
        let Ok(auth) = self.auth.lock() else {
            return;
        };
        if auth.is_joined() {
            return;
        }
        let Ok(_sess) = self.intent_session.lock() else {
            return;
        };
        let Ok(mut pending) = self.pending_intent_session.lock() else {
            return;
        };
        if pending.is_some() {
            log::info!("clear orphan pending Intent session (not joined)");
            *pending = None;
        }
        if let Ok(mut retry) = self.pending_retry.lock() {
            *retry = None;
        }
    }

    /// Back off pending Token retries (1s → 2s → … → 30s).
    pub fn note_pending_token_failure(&self) {
        const BACKOFF_START: Duration = Duration::from_secs(1);
        const BACKOFF_MAX: Duration = Duration::from_secs(30);
        let now = Instant::now();
        let Ok(mut retry) = self.pending_retry.lock() else {
            return;
        };
        let last_wait = retry.map(|(_, w)| w).unwrap_or(Duration::ZERO);
        let wait = if last_wait.is_zero() {
            BACKOFF_START
        } else {
            last_wait.saturating_mul(2).min(BACKOFF_MAX)
        };
        *retry = Some((now + wait, wait));
    }

    /// Clear pending fetch backoff after a successful commit.
    pub fn clear_pending_token_backoff(&self) {
        if let Ok(mut retry) = self.pending_retry.lock() {
            *retry = None;
        }
    }

    /// When to next attempt a pending Token fetch (`None` = immediately if pending).
    pub fn pending_retry_not_before(&self) -> Option<Instant> {
        self.pending_retry
            .lock()
            .ok()
            .and_then(|g| g.map(|(t, _)| t))
    }

    /// Commit pending Intent key + Room Token together.
    /// Lock order: auth → intent_session → pending_intent_session.
    pub fn commit_pending_session_with_token(
        &self,
        expected_pub_b64: &str,
        guest: crate::world_token::GuestToken,
        local_sub: String,
    ) -> bool {
        let Ok(mut auth) = self.auth.lock() else {
            return false;
        };
        let Ok(mut sess) = self.intent_session.lock() else {
            return false;
        };
        let Ok(mut pending) = self.pending_intent_session.lock() else {
            return false;
        };
        if !auth.is_joined() {
            return false;
        }
        let Some(pending_sess) = pending.as_ref() else {
            return false;
        };
        if pending_sess.session_pub_b64() != expected_pub_b64 {
            return false;
        }
        let Some(mut new_sess) = pending.take() else {
            return false;
        };
        new_sess.mark_bind_pending();
        let room_key = guest.room_key;
        let room_key_epoch = guest.room_key_epoch;
        auth.apply_room_refresh(guest.token, local_sub, guest.expires_in, guest.allow_p2p);
        *sess = Some(new_sess);
        self.last_intent_seq.store(0, Ordering::Release);
        self.last_acked_intent_seq
            .store(ACKED_INTENT_SEQ_UNSET, Ordering::Release);
        drop(pending);
        drop(sess);
        drop(auth);
        if let Ok(mut q) = self.grab_release_commits.lock() {
            q.clear();
        }
        if let Ok(mut owned) = self.owned_prediction.lock() {
            owned.reset_intent_seq_gate();
        }
        self.note_room_aead_from_refresh(room_key, room_key_epoch);
        self.clear_pending_token_backoff();
        true
    }

    /// Refresh current live session Token only if `session_pub` still matches.
    /// Lock order: auth → intent_session → pending_intent_session.
    pub fn apply_room_token_if_session_matches(
        &self,
        expected_pub_b64: &str,
        guest: crate::world_token::GuestToken,
        local_sub: String,
    ) -> bool {
        let Ok(mut auth) = self.auth.lock() else {
            return false;
        };
        let Ok(mut sess) = self.intent_session.lock() else {
            return false;
        };
        let Ok(pending) = self.pending_intent_session.lock() else {
            return false;
        };
        if !auth.is_joined() {
            return false;
        }
        let Some(s) = sess.as_mut() else {
            return false;
        };
        if s.session_pub_b64() != expected_pub_b64 {
            return false;
        }
        let room_key = guest.room_key;
        let room_key_epoch = guest.room_key_epoch;
        auth.apply_room_refresh(guest.token, local_sub, guest.expires_in, guest.allow_p2p);
        s.mark_bind_pending();
        drop(pending);
        drop(sess);
        drop(auth);
        self.note_room_aead_from_refresh(room_key, room_key_epoch);
        true
    }

    /// Wake the background refresh loop without waiting a full poll interval.
    pub fn force_room_token_refresh_soon(&self) {
        if let Ok(mut auth) = self.auth.lock() {
            if auth.is_joined() {
                auth.room_deadline = Some(Instant::now());
            }
        }
    }

    /// Same host dropped our session (Presence reclaim): keep key, resend Room Token binds.
    /// Also re-declare liveliness — reclaim often follows wire Delete of the current jti.
    ///
    /// `reason` is logged so stall UX (`host alive stall`) is not misread as Presence-only (#525).
    pub fn request_intent_rebind(&self, reason: &str) {
        let mut marked_bind = false;
        let mut already_pending = false;
        if let Ok(mut sess) = self.intent_session.lock() {
            if let Some(s) = sess.as_mut() {
                if s.bind_pending() {
                    already_pending = true;
                } else {
                    s.mark_bind_pending();
                    marked_bind = true;
                }
            }
        }
        let mut liveliness_set = false;
        if let Ok(mut auth) = self.auth.lock() {
            if auth.is_joined() {
                if !auth.liveliness_rebind {
                    liveliness_set = true;
                }
                auth.liveliness_rebind = true;
            }
        }
        if marked_bind || liveliness_set {
            log::info!(
                "intent+liveliness rebind pending ({reason}; bind_new={marked_bind} liveliness_new={liveliness_set})"
            );
        } else if already_pending {
            log::debug!(
                "intent+liveliness rebind reaffirmed ({reason}; bind already pending; liveliness kept true)"
            );
        }
    }
}

/// Build world mesh GPU buffers. Empty shell uses a 1-vert dummy + `index_count=0` (x007d).
fn world_mesh_buffers(device: &wgpu::Device, mesh: &CpuMesh) -> (wgpu::Buffer, wgpu::Buffer, u32) {
    if mesh.indices.is_empty() {
        let dummy = [MeshVertex {
            position: [0.0, 0.0, 0.0],
            normal: crate::mesh::DEFAULT_NORMAL,
            tangent: crate::mesh::DEFAULT_TANGENT,
            uv0: [0.0, 0.0],
        }];
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh-vertices-empty"),
            contents: bytemuck::cast_slice(&dummy),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh-indices-empty"),
            contents: bytemuck::cast_slice(&[0u32]),
            usage: wgpu::BufferUsages::INDEX,
        });
        return (vertex_buffer, index_buffer, 0);
    }
    let vertices: Vec<MeshVertex> = mesh
        .positions
        .iter()
        .enumerate()
        .map(|(i, &position)| MeshVertex {
            position,
            normal: mesh
                .normals
                .get(i)
                .copied()
                .unwrap_or(crate::mesh::DEFAULT_NORMAL),
            tangent: mesh
                .tangents
                .get(i)
                .copied()
                .unwrap_or(crate::mesh::DEFAULT_TANGENT),
            uv0: mesh.uv0.get(i).copied().unwrap_or([0.0, 0.0]),
        })
        .collect();
    let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mesh-vertices"),
        contents: bytemuck::cast_slice(&vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("mesh-indices"),
        contents: bytemuck::cast_slice(&mesh.indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    (vertex_buffer, index_buffer, mesh.indices.len() as u32)
}

/// Upload an RGBA8 sRGB texture and bind it with `sampler` to `@group(1)`.
///
/// Fail-closed: returns `None` when dimensions exceed `max_texture_dimension_2d`, are zero,
/// overflow byte stride, or do not match `pixels.len()`.
#[allow(clippy::too_many_arguments)]
fn create_srgb_texture_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    material_pbs_buffer: &wgpu::Buffer,
    width: u32,
    height: u32,
    pixels: &[u8],
    label: &str,
) -> Option<wgpu::BindGroup> {
    let max_dim = device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width > max_dim || height > max_dim {
        log::warn!("skipping texture `{label}`: dims {width}x{height} outside 1..={max_dim}");
        return None;
    }
    let bytes_per_row = width.checked_mul(4)?;
    let expected_len = (bytes_per_row as usize).checked_mul(height as usize)?;
    if pixels.len() != expected_len {
        log::warn!(
            "skipping texture `{label}`: pixel buffer len {} != expected {expected_len}",
            pixels.len()
        );
        return None;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: material_pbs_buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(std::mem::size_of::<
                        crate::material::MaterialPbsUniform,
                    >() as u64),
                }),
            },
        ],
    }))
}

/// GPU buffers for one remounted world GLB (#354).
struct GpuWorldMesh {
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    index_count: u32,
    radius: f32,
    base_color_bg: Option<wgpu::BindGroup>,
    /// Tracks whether the source `CpuMesh` carried `base_color` so a rejected/oversized GPU
    /// texture upload does not trigger repeated re-upload attempts on subsequent polls.
    has_source_base_color: bool,
}

#[derive(Default)]
struct MeshLodCache {
    pass_gen: u64,
    entries: HashMap<u32, (crate::asset_decode_budget::MeshLodLevel, u64)>,
}

pub struct SceneGpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub pipeline: wgpu::RenderPipeline,
    /// Surface / swapchain format used when this SceneGpu's pipelines were built.
    pub surface_format: wgpu::TextureFormat,
    /// blake3 → GPU mesh cache (multi-GLB; #354).
    world_meshes: HashMap<String, GpuWorldMesh>,
    /// Per-entity distance LOD hysteresis state with pass-generation pruning (S16 / S23).
    mesh_lod_state: MeshLodCache,
    /// MainHub / Leave: skip floor + world GLB draw.
    empty_shell: bool,
    floor_vertex_buffer: wgpu::Buffer,
    floor_index_buffer: wgpu::Buffer,
    floor_index_count: u32,
    box_vertex_buffer: wgpu::Buffer,
    box_index_buffer: wgpu::Buffer,
    box_index_count: u32,
    /// Dynamic-offset uniform slot pool shared by floor, meshes, boxes, and remotes (S23).
    draw_uniforms: DrawUniformPool,
    /// Reusable per-frame pose & draw-list cache populated once per frame in `sync_epoch_gpu` (S23).
    draw_cache: DrawFrameCache,
    shared: Arc<SharedState>,
    last_pose_log: Instant,
    /// Prev/Curr/Out storage + params for appearance-only interpolate (x0090/x0091).
    epoch_buffers: crate::epoch_view::EpochGpuBuffers,
    epoch_interp_pipeline: wgpu::ComputePipeline,
    epoch_interp_bg: wgpu::BindGroup,
    /// Render bind layout (uniform + epoch_out storage).
    draw_bgl: wgpu::BindGroupLayout,
    /// Material bind layout (@group(1): baseColor texture + sampler; R0-2).
    material_bgl: wgpu::BindGroupLayout,
    /// Shared linear sampler for world baseColor textures (R0-2).
    base_color_sampler: wgpu::Sampler,
    /// 1×1 white sRGB fallback bind group for untextured meshes / floor / boxes (R0-2).
    default_white_bg: wgpu::BindGroup,
    /// Per-entity dynamic-offset PBS & Toon material uniform table (S18).
    material_table: crate::material::MaterialTableGpu,
    /// Standard Toon (lilToon core) pipeline & backface-extruded Outline pipeline (R1-3).
    /// Shares `@group(0)` and `@group(2)` (`FrameLights`) with the PBS `pipeline`.
    toon_pipeline: wgpu::RenderPipeline,
    toon_outline_pipeline: wgpu::RenderPipeline,
    #[allow(dead_code)] // Used for per-mesh Toon material bind groups.
    toon_material_bgl: wgpu::BindGroupLayout,
    /// Default Toon bind group (1x1 white baseColor + MatCap + dynamic Toon uniform buffer).
    toon_default_bg: wgpu::BindGroup,
    /// Unified `@group(2)` FrameLights GPU buffers & bind group (R1-1).
    frame_lights_gpu: crate::lighting::FrameLightsGpu,
    /// `entity_id` → index in last `epoch_out` pack (full active; x0091).
    epoch_entity_pack: HashMap<u32, u32>,
    /// Reusable per-frame buffer for active SoftLease co-editing presence outlines (S10 / S23).
    coedit_presence_buf: HashMap<u32, crate::soft_lease_hint::CoeditPresenceKind>,
}

impl SceneGpu {
    pub fn from_device(
        device: wgpu::Device,
        queue: wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        mesh: &CpuMesh,
        shared: Arc<SharedState>,
    ) -> Result<Self> {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniform-epoch-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(
                            std::mem::size_of::<Uniforms>() as u64,
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material-base-color-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                            crate::material::MaterialPbsUniform,
                        >()
                            as u64),
                    },
                    count: None,
                },
            ],
        });

        let material_table = crate::material::MaterialTableGpu::new(&device, &queue);

        let base_color_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("world-base-color-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let default_white_bg = create_srgb_texture_bind_group(
            &device,
            &queue,
            &material_bgl,
            &base_color_sampler,
            &material_table.pbs_buffer,
            1,
            1,
            &[255, 255, 255, 255],
            "default-white-base-color",
        )
        .expect("1x1 white fallback texture must always fit device limits");

        let initial_lights = crate::lighting::FrameLightsPacker::new_default();
        let frame_lights_gpu =
            crate::lighting::FrameLightsGpu::new(&device, &queue, &initial_lights);

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout, &material_bgl, &frame_lights_gpu.bgl],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<MeshVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x3,
                        1 => Float32x3,
                        2 => Float32x4,
                        3 => Float32x2,
                    ],
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // Standard Toon (lilToon core) + backface-extruded Outline pipelines (R1-3).
        // Shares `@group(0)` (Uniforms + epoch_out) and `@group(2)` (FrameLights) with PBS.
        let toon_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("world-toon-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader_toon.wgsl").into()),
        });

        let toon_material_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material-toon-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                            crate::material::MaterialToonUniform,
                        >()
                            as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let toon_white_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("toon-default-white-tex"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &toon_white_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255, 255, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let toon_white_view = toon_white_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let toon_default_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("toon-default-bg"),
            layout: &toon_material_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&toon_white_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&base_color_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &material_table.toon_buffer,
                        offset: 0,
                        size: std::num::NonZeroU64::new(std::mem::size_of::<
                            crate::material::MaterialToonUniform,
                        >() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&toon_white_view),
                },
            ],
        });

        let toon_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("toon-pipeline-layout"),
            bind_group_layouts: &[
                &bind_group_layout,
                &toon_material_bgl,
                &frame_lights_gpu.bgl,
            ],
            push_constant_ranges: &[],
        });

        let mesh_vertex_attrs = wgpu::vertex_attr_array![
            0 => Float32x3,
            1 => Float32x3,
            2 => Float32x4,
            3 => Float32x2,
        ];
        let mesh_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<MeshVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &mesh_vertex_attrs,
        };

        let toon_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("toon-mesh-pipeline"),
            layout: Some(&toon_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &toon_shader,
                entry_point: Some("vs_main"),
                buffers: std::slice::from_ref(&mesh_vertex_layout),
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &toon_shader,
                entry_point: Some("fs_toon"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let toon_outline_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("toon-outline-pipeline"),
                layout: Some(&toon_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &toon_shader,
                    entry_point: Some("vs_outline"),
                    buffers: std::slice::from_ref(&mesh_vertex_layout),
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &toon_shader,
                    entry_point: Some("fs_outline"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: surface_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: Some(wgpu::Face::Front),
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            });

        // Boot / Leave empty shell: no world GLB until Manifest remount upserts (#354).
        let empty_shell = mesh.indices.is_empty();
        let mut world_meshes = HashMap::new();
        if !empty_shell {
            // Non-empty boot mesh (tests / rare): treat as anonymous key so draw can fall back.
            let (vertex_buffer, index_buffer, index_count) = world_mesh_buffers(&device, mesh);
            let base_color_bg = mesh.base_color.as_ref().and_then(|img| {
                create_srgb_texture_bind_group(
                    &device,
                    &queue,
                    &material_bgl,
                    &base_color_sampler,
                    &material_table.pbs_buffer,
                    img.width,
                    img.height,
                    &img.pixels,
                    "world-mesh-base-color",
                )
            });
            world_meshes.insert(
                String::new(),
                GpuWorldMesh {
                    vertex_buffer,
                    index_buffer,
                    index_count,
                    radius: mesh.radius.max(1e-3),
                    base_color_bg,
                    has_source_base_color: mesh.base_color.is_some(),
                },
            );
        }

        let e = FLOOR_EXTENT;
        let floor_n = crate::mesh::DEFAULT_NORMAL;
        // +U = +X, +V = +Z, N = +Y → cross(N, T) = -Z = -V → handedness w = -1.0.
        let floor_t = [1.0, 0.0, 0.0, -1.0];
        let floor_verts = [
            MeshVertex {
                position: [-e, 0.0, -e],
                normal: floor_n,
                tangent: floor_t,
                uv0: [0.0, 0.0],
            },
            MeshVertex {
                position: [e, 0.0, -e],
                normal: floor_n,
                tangent: floor_t,
                uv0: [1.0, 0.0],
            },
            MeshVertex {
                position: [e, 0.0, e],
                normal: floor_n,
                tangent: floor_t,
                uv0: [1.0, 1.0],
            },
            MeshVertex {
                position: [-e, 0.0, e],
                normal: floor_n,
                tangent: floor_t,
                uv0: [0.0, 1.0],
            },
        ];
        // CCW when viewed from +Y so geometric normal aligns with `floor_n = +Y`.
        let floor_indices: [u32; 6] = [0, 3, 2, 0, 2, 1];
        let floor_vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("floor-vertices"),
            contents: bytemuck::cast_slice(&floor_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let floor_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("floor-indices"),
            contents: bytemuck::cast_slice(&floor_indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        const EPOCH_GPU_INITIAL_CAPACITY: u32 = 64;
        let (epoch_interp_pipeline, epoch_interp_bgl) =
            crate::epoch_view::create_interpolate_pipeline(&device);
        let epoch_buffers =
            crate::epoch_view::EpochGpuBuffers::new(&device, EPOCH_GPU_INITIAL_CAPACITY);
        let epoch_interp_bg =
            crate::epoch_view::make_interp_bind_group(&device, &epoch_interp_bgl, &epoch_buffers);

        let (box_verts, box_indices) = unit_cube_mesh();
        let box_vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("box-vertices"),
            contents: bytemuck::cast_slice(&box_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let box_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("box-indices"),
            contents: bytemuck::cast_slice(&box_indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let draw_uniforms = DrawUniformPool::new(
            &device,
            &bind_group_layout,
            &epoch_buffers.out,
            INITIAL_DRAW_UNIFORM_CAPACITY,
        );

        Ok(Self {
            device,
            queue,
            pipeline,
            surface_format,
            world_meshes,
            mesh_lod_state: MeshLodCache::default(),
            empty_shell,
            floor_vertex_buffer,
            floor_index_buffer,
            floor_index_count: floor_indices.len() as u32,
            box_vertex_buffer,
            box_index_buffer,
            box_index_count: box_indices.len() as u32,
            draw_uniforms,
            draw_cache: DrawFrameCache::default(),
            shared,
            last_pose_log: Instant::now(),
            epoch_buffers,
            epoch_interp_pipeline,
            epoch_interp_bg,
            draw_bgl: bind_group_layout,
            material_bgl,
            base_color_sampler,
            default_white_bg,
            material_table,
            toon_pipeline,
            toon_outline_pipeline,
            toon_material_bgl,
            toon_default_bg,
            frame_lights_gpu,
            epoch_entity_pack: HashMap::new(),
            coedit_presence_buf: HashMap::new(),
        })
    }

    /// Apply cumulative pending remount snapshot (multi-GLB upsert / Leave empty shell; #354).
    ///
    /// Re-uploads only blake3s missing from the GPU cache (or after retain removed them).
    /// Placeholder→Ready for the same hex still re-uploads because remount clears that key
    /// via pending replace on upsert (same CpuMesh slot overwritten → we compare radius+index
    /// count as a cheap dirty check is insufficient; always replace existing keys when the
    /// pending snapshot lists them after an epoch bump that changed that entry).
    pub fn apply_world_mesh_state(&mut self, state: &PendingWorldMeshState) {
        if state.empty_shell {
            self.world_meshes.clear();
            self.mesh_lod_state.entries.clear();
            self.empty_shell = true;
            log::info!("SceneGpu world meshes cleared (empty shell)");
            return;
        }
        self.empty_shell = false;
        // Drop GPU entries no longer in the pending snapshot.
        self.world_meshes
            .retain(|blake3, _| state.meshes.contains_key(blake3));
        if state.meshes.is_empty() {
            self.mesh_lod_state.entries.clear();
        }
        for (blake3, mesh) in &state.meshes {
            // Skip re-upload when GPU already has this key with matching index_count+radius
            // (same successful remount polled again by a second surface / recreate).
            if let Some(existing) = self.world_meshes.get(blake3) {
                let radius = mesh.radius.max(1e-3);
                if existing.index_count == mesh.indices.len() as u32
                    && (existing.radius - radius).abs() < 1e-6
                    && existing.has_source_base_color == mesh.base_color.is_some()
                {
                    continue;
                }
            }
            let (vertex_buffer, index_buffer, index_count) = world_mesh_buffers(&self.device, mesh);
            let base_color_bg = mesh.base_color.as_ref().and_then(|img| {
                create_srgb_texture_bind_group(
                    &self.device,
                    &self.queue,
                    &self.material_bgl,
                    &self.base_color_sampler,
                    &self.material_table.pbs_buffer,
                    img.width,
                    img.height,
                    &img.pixels,
                    "world-mesh-base-color",
                )
            });
            self.world_meshes.insert(
                blake3.clone(),
                GpuWorldMesh {
                    vertex_buffer,
                    index_buffer,
                    index_count,
                    radius: mesh.radius.max(1e-3),
                    base_color_bg,
                    has_source_base_color: mesh.base_color.is_some(),
                },
            );
            log::info!(
                "SceneGpu world mesh upsert: blake3={} indices={index_count} radius={:.3}",
                &blake3[..8.min(blake3.len())],
                mesh.radius.max(1e-3)
            );
        }
    }

    pub fn coin_pose(&self) -> EntityPose {
        let mesh_id = self.shared.mesh_entity_id();
        let id = if mesh_id == 0 {
            MESH_ENTITY_ID
        } else {
            mesh_id
        };
        self.shared
            .world
            .lock()
            .ok()
            .and_then(|w| w.entities.get(&id).copied())
            .unwrap_or_default()
    }

    /// Display-frame eye at `local_user_root` (x0092; delegates to [`SharedState::user_root_pose`]).
    pub fn user_root_pose(&self) -> EntityPose {
        self.shared.user_root_pose()
    }

    pub fn look(&self) -> CameraLook {
        self.shared.look.lock().ok().map(|g| *g).unwrap_or_default()
    }

    pub fn maybe_log_pose(&mut self) {
        let coin = self.coin_pose();
        let user = self.user_root_pose();
        if self.last_pose_log.elapsed() >= Duration::from_secs(1) {
            log::info!(
                "poses: coin=({:.3},{:.3},{:.3}) user_root=({:.3},{:.3},{:.3})",
                coin.x,
                coin.y,
                coin.z,
                user.x,
                user.y,
                user.z
            );
            self.last_pose_log = Instant::now();
        }
    }

    /// Desktop FPS camera at user_root with client-local yaw/pitch.
    pub fn desktop_view_proj(eye: EntityPose, look: CameraLook, aspect: f32) -> (Mat4, Mat4) {
        let yaw = look.yaw;
        let pitch = look.pitch.clamp(-1.54, 1.54);
        let forward = Vec3::new(
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            -yaw.cos() * pitch.cos(),
        )
        .normalize();
        let eye_pos = Vec3::new(eye.x, eye.y, eye.z);
        let view = Mat4::look_at_rh(eye_pos, eye_pos + forward, Vec3::Y);
        // Standard-Z depth (near=0.05, far=10_000.0). Non-guarantee: Reversed-Z is not yet
        // adopted, so adjacent distant geometry (>1 km) may exhibit depth quantization / Z-fighting.
        let proj = Mat4::perspective_rh(70.0_f32.to_radians(), aspect, 0.05, 10_000.0);
        (view, proj)
    }

    /// Upload Prev/Curr (full active), dispatch interpolate, refresh entity→pack map.
    ///
    /// Call **once per displayed frame** (Desktop once; XR once before the eye loop) —
    /// not inside per-eye [`Self::draw_world`]. Draw reads `epoch_out` (x0091).
    ///
    /// CPU pose cache (Grab/color) and GPU compute both apply the same frozen α —
    /// intentional dual path (no readback). Future MDI / CPU-only draw may drop compute.
    pub fn sync_epoch_gpu(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.refresh_draw_pose_cache();
        // Reuse frame-start freeze (Grab/color); only begin here if nothing froze yet.
        let Some(frame) = self.shared.epoch.display_frame_snapshot() else {
            return;
        };
        let n = frame.curr_rows.len() as u32;
        if n > self.epoch_buffers.capacity {
            let new_cap = n.next_power_of_two().max(64);
            self.epoch_buffers = crate::epoch_view::EpochGpuBuffers::new(&self.device, new_cap);
            let layout = self.epoch_interp_pipeline.get_bind_group_layout(0);
            self.epoch_interp_bg = crate::epoch_view::make_interp_bind_group(
                &self.device,
                &layout,
                &self.epoch_buffers,
            );
            self.rebuild_draw_bind_groups();
        }
        crate::epoch_view::fill_entity_pack_index(
            &mut self.epoch_entity_pack,
            &frame.faces.curr,
            &frame.curr_rows,
        );
        self.epoch_buffers.upload_faces(
            &self.queue,
            &frame.prev_rows,
            &frame.curr_rows,
            frame.alpha,
        );
        if n == 0 {
            return;
        }
        {
            let mut cpass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("epoch-interpolate"),
                timestamp_writes: None,
            });
            cpass.set_pipeline(&self.epoch_interp_pipeline);
            cpass.set_bind_group(0, &self.epoch_interp_bg, &[]);
            cpass.dispatch_workgroups(n.div_ceil(64), 1, 1);
        }
    }

    /// Snapshot world poses once per frame into reusable scratch buffers so [`Self::draw_world`]
    /// never locks `shared.world` or allocates per-eye `Vec`s (S23).
    fn refresh_draw_pose_cache(&mut self) {
        self.draw_cache.mesh_poses.clear();
        self.draw_cache.box_poses.clear();
        self.draw_cache.remote_poses.clear();

        let listed = self.shared.scene_meshes();
        let box_defs = self.shared.box_defs_snapshot();
        let local_root = self.shared.local_user_root();

        if let Ok(w) = self.shared.world.lock() {
            if listed.is_empty() {
                let mid = self.shared.mesh_entity_id();
                let id = if mid != 0 { mid } else { MESH_ENTITY_ID };
                if let Some(&pose) = w.entities.get(&id) {
                    self.draw_cache.mesh_poses.push((id, String::new(), pose));
                }
            } else {
                for (id, blake3) in listed {
                    if let Some(&pose) = w.entities.get(&id) {
                        self.draw_cache.mesh_poses.push((id, blake3, pose));
                    }
                }
            }

            for (&id, &pose) in &w.entities {
                if let Some(&he) = box_defs.half_extents.get(&id) {
                    self.draw_cache.box_poses.push((id, pose, he));
                }
                if is_user_root_entity(id)
                    && (local_root == LOCAL_USER_ROOT_UNSET || id != local_root)
                {
                    self.draw_cache.remote_poses.push((id, pose));
                }
            }
        }
    }

    fn rebuild_draw_bind_groups(&mut self) {
        self.draw_uniforms.rebuild_bind_group(
            &self.device,
            &self.draw_bgl,
            &self.epoch_buffers.out,
        );
    }

    /// Resolve draw uniforms: epoch pack when mirrored, else CPU `EntityPose` model.
    #[allow(clippy::too_many_arguments)] // draw path packs epoch/owned flags with TRS
    fn draw_uniforms_for(
        &self,
        view_proj: Mat4,
        camera_pos: Vec3,
        entity_id: u32,
        pose: EntityPose,
        pred_override: bool,
        scale_mul: Vec3,
        extra_rot: glam::Quat,
        color: [f32; 4],
    ) -> Uniforms {
        let encode_srgb = !self.surface_format.is_srgb();
        // Local prediction override (x00ab Grab or x00e6 PendingLocalOps) must win over
        // Epoch `out[pack]` (which ignores CPU TRS). Flag comes from `display_pose_for_draw`.
        if pred_override {
            let model = Mat4::from_scale_rotation_translation(
                pose.scale() * scale_mul,
                pose.rotation() * extra_rot,
                pose.position(),
            );
            return Uniforms::with_model(view_proj, model, color)
                .with_encode_srgb(encode_srgb)
                .with_camera_pos(camera_pos);
        }
        if let Some(&pack) = self.epoch_entity_pack.get(&entity_id) {
            Uniforms::with_epoch(view_proj, pack, scale_mul, extra_rot, color)
                .with_encode_srgb(encode_srgb)
                .with_camera_pos(camera_pos)
        } else {
            let model = Mat4::from_scale_rotation_translation(
                pose.scale() * scale_mul,
                pose.rotation() * extra_rot,
                pose.position(),
            );
            Uniforms::with_model(view_proj, model, color)
                .with_encode_srgb(encode_srgb)
                .with_camera_pos(camera_pos)
        }
    }

    /// Apply Per-Entity Material / Light parameters from the frozen per-frame [`FrameViewPair`]
    /// to GPU buffers (S7 / S18).
    ///
    /// Material table rebuild & upload is skipped when the scene generation is unchanged.
    /// Updates GPU uniform/storage buffers via `queue.write_buffer` only (no PSO rebuild).
    pub fn apply_frame_material_light(&mut self, frame: &crate::spatial_lens::FrameViewPair) {
        self.apply_frame_material_light_with_overlay(frame, None, None);
    }

    /// Same as [`Self::apply_frame_material_light`], also folding uncommitted `pending` / `draft`
    /// material edits for 0-latency local preview (S18).
    pub fn apply_frame_material_light_with_overlay(
        &mut self,
        frame: &crate::spatial_lens::FrameViewPair,
        pending: Option<&crate::pending_edits::PendingEditOverlay>,
        draft: Option<&crate::spatial_lens::frame_view::InspectorDraft>,
    ) {
        let ov_guard = self.shared.volatile_visual_overrides.lock().ok();
        let emissive_ov = ov_guard
            .as_deref()
            .map(|ov| (ov.emissive_rev, &ov.material_emissive));
        let light_ov = ov_guard.as_deref().map(|ov| &ov.light_intensity);

        self.material_table.upload_if_dirty_with_overrides(
            &self.queue,
            &frame.scene,
            pending,
            draft,
            emissive_ov,
        );

        let mut lights = crate::lighting::FrameLightsPacker::new_default();
        lights.pack_from_frame_with_overrides(frame, light_ov);
        self.frame_lights_gpu.upload(&self.queue, &lights);
    }

    /// Render the world into `color_view` / `depth_view`.
    ///
    /// # Precondition
    /// Callers must call [`Self::sync_epoch_gpu`] once per displayed frame before calling
    /// [`Self::draw_world`] (Desktop once; XR once before the eye loop) so `draw_cache` and
    /// `epoch_buffers` hold the current frame's frozen pose snapshot.
    #[allow(clippy::too_many_arguments)] // render pass bundling; highlight is Desktop-only pad
    pub fn draw_world(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        depth_view: &wgpu::TextureView,
        view: Mat4,
        proj: Mat4,
        load_op: wgpu::LoadOp<wgpu::Color>,
        // Desktop aim / held Grab highlight (entity id), if any.
        highlight_entity: Option<u32>,
    ) {
        let view_proj = proj * view;
        let view_det = view.determinant();
        let camera_pos = if view_det.is_finite() && view_det.abs() > 1e-12 {
            view.inverse().col(3).truncate()
        } else {
            Vec3::ZERO
        };

        let local_actor_id = self.shared.local_actor_id();
        if let Ok(mut hints) = self.shared.soft_lease_hints.lock() {
            hints.fill_active_presence(
                std::time::Instant::now(),
                local_actor_id,
                &mut self.coedit_presence_buf,
            );
        } else {
            self.coedit_presence_buf.clear();
        }

        // Phase 1 (before render pass): pack all uniforms into the dynamic-offset pool with zero
        // fixed 16-slot cap and zero `shared.world.lock()` inside `draw_world` (S23).
        self.draw_uniforms.begin_pass();
        self.draw_cache.mesh_draws.clear();
        self.draw_cache.pbs_box_draws.clear();
        self.draw_cache.toon_box_draws.clear();
        self.draw_cache.remote_draws.clear();

        let floor_offset = if !self.empty_shell {
            let floor_uniforms =
                Uniforms::with_model(view_proj, Mat4::IDENTITY, [0.22, 0.24, 0.28, 1.0])
                    .with_encode_srgb(!self.surface_format.is_srgb())
                    .with_camera_pos(camera_pos);
            let floor_off = self.draw_uniforms.push(&floor_uniforms);

            let mesh_tilt = glam::Quat::from_rotation_x(0.25);
            self.mesh_lod_state.pass_gen = self.mesh_lod_state.pass_gen.wrapping_add(1);
            let pass_gen = self.mesh_lod_state.pass_gen;

            for (pose_idx, &(id, ref blake3, wire)) in self.draw_cache.mesh_poses.iter().enumerate()
            {
                let Some(gpu_mesh) = self.world_meshes.get(blake3.as_str()) else {
                    continue;
                };
                if gpu_mesh.index_count == 0 {
                    continue;
                }
                let (display, pred_override) = self.shared.display_pose_for_draw(id, wire);
                if !display.is_draw_safe() {
                    continue;
                }
                let dist_m = Vec3::new(display.x, display.y, display.z).distance(camera_pos);
                let entry = self.mesh_lod_state.entries.entry(id).or_default();
                let lod = crate::asset_decode_budget::select_mesh_lod(dist_m, entry.0);
                *entry = (lod, pass_gen);
                let use_proxy_box = lod == crate::asset_decode_budget::MeshLodLevel::ProxyBox;
                let visual_scale = if use_proxy_box {
                    alchemy_shared_sim::PHYS_BALL_RADIUS * 1.9
                } else {
                    (alchemy_shared_sim::PHYS_BALL_RADIUS * 0.95 / gpu_mesh.radius.max(1e-3))
                        .clamp(0.02, 4.0)
                };
                let scale_mul = Vec3::splat(visual_scale);
                if !scale_mul_draw_safe(scale_mul) {
                    continue;
                }
                let mesh_color = if !use_proxy_box && gpu_mesh.base_color_bg.is_some() {
                    [1.0, 1.0, 1.0, 1.0]
                } else {
                    let height_t = (display.y / 5.0).clamp(0.0, 1.0);
                    [
                        (0.95 * height_t + 0.15).min(1.0),
                        (0.75 * (1.0 - height_t) + 0.25).min(1.0),
                        0.2,
                        1.0,
                    ]
                };
                let presence_mode =
                    presence_outline_mode(self.coedit_presence_buf.get(&id).copied());
                let mesh_uniforms = self
                    .draw_uniforms_for(
                        view_proj,
                        camera_pos,
                        id,
                        display,
                        pred_override,
                        scale_mul,
                        mesh_tilt,
                        mesh_color,
                    )
                    .with_presence_outline(presence_mode);
                let Some(uniform_offset) = self.draw_uniforms.push(&mesh_uniforms) else {
                    break;
                };
                let (entity_is_toon, mat_offset) = self.material_table.resolve_entity_offset(id);
                self.draw_cache.mesh_draws.push(PreparedMeshDraw {
                    pose_idx,
                    uniform_offset,
                    entity_is_toon,
                    mat_offset,
                    use_proxy_box,
                    presence_mode,
                });
            }
            self.mesh_lod_state
                .entries
                .retain(|_, (_, gen)| *gen == pass_gen);
            floor_off
        } else {
            None
        };

        let identity_rot = glam::Quat::IDENTITY;
        for &(id, wire, he) in &self.draw_cache.box_poses {
            let scale_mul = Vec3::splat(he * 2.0);
            let (display, pred_override) = self.shared.display_pose_for_draw(id, wire);
            if !display.is_draw_safe() || !scale_mul_draw_safe(scale_mul) {
                continue;
            }
            let mut color = wire.color();
            if highlight_entity == Some(id) {
                color = [
                    (color[0] * 0.35 + 0.65).min(1.0),
                    (color[1] * 0.35 + 0.65).min(1.0),
                    (color[2] * 0.35 + 0.65).min(1.0),
                    1.0,
                ];
            }
            let presence_mode = presence_outline_mode(self.coedit_presence_buf.get(&id).copied());
            let box_uniforms = self
                .draw_uniforms_for(
                    view_proj,
                    camera_pos,
                    id,
                    display,
                    pred_override,
                    scale_mul,
                    identity_rot,
                    color,
                )
                .with_presence_outline(presence_mode);
            let Some(uniform_offset) = self.draw_uniforms.push(&box_uniforms) else {
                break;
            };
            let (entity_is_toon, mat_offset) = self.material_table.resolve_entity_offset(id);
            if entity_is_toon {
                self.draw_cache
                    .toon_box_draws
                    .push((uniform_offset, mat_offset, presence_mode));
            } else {
                self.draw_cache
                    .pbs_box_draws
                    .push((uniform_offset, mat_offset, presence_mode));
            }
        }

        // Personal-space fade (x0152): the viewer is the display-frame eye of local user_root.
        let eye = self.shared.user_root_pose().position();
        for &(id, pose) in &self.draw_cache.remote_poses {
            let scale_mul = Vec3::splat(REMOTE_ROOT_HALF_EXTENT * 2.0);
            let (display, pred_override) = self.shared.display_pose_for_draw(id, pose);
            if !display.is_draw_safe() || !scale_mul_draw_safe(scale_mul) {
                continue;
            }
            let opacity = self
                .shared
                .avatar_opacity(id, (display.position() - eye).length());
            if opacity <= 0.0 {
                continue;
            }
            let box_uniforms = self
                .draw_uniforms_for(
                    view_proj,
                    camera_pos,
                    id,
                    display,
                    pred_override,
                    scale_mul,
                    identity_rot,
                    display.color(),
                )
                .with_opacity(opacity);
            let Some(uniform_offset) = self.draw_uniforms.push(&box_uniforms) else {
                break;
            };
            self.draw_cache.remote_draws.push(uniform_offset);
        }

        // Single batched upload (auto-growing GPU buffer when slot_count > capacity).
        self.draw_uniforms.upload(
            &self.device,
            &self.queue,
            &self.draw_bgl,
            &self.epoch_buffers.out,
        );

        // Phase 2: render pass reading the single dynamic-offset uniform bind group.
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: load_op,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(2, &self.frame_lights_gpu.bind_group, &[]);

            if let Some(floor_off) = floor_offset {
                pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[floor_off]);
                pass.set_bind_group(1, &self.default_white_bg, &[0]);
                pass.set_vertex_buffer(0, self.floor_vertex_buffer.slice(..));
                pass.set_index_buffer(self.floor_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..self.floor_index_count, 0, 0..1);

                for draw in &self.draw_cache.mesh_draws {
                    let (_, ref blake3, _) = self.draw_cache.mesh_poses[draw.pose_idx];
                    let Some(gpu_mesh) = self.world_meshes.get(blake3.as_str()) else {
                        continue;
                    };
                    pass.set_pipeline(if draw.entity_is_toon {
                        &self.toon_pipeline
                    } else {
                        &self.pipeline
                    });
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[draw.uniform_offset]);
                    pass.set_bind_group(
                        1,
                        if draw.entity_is_toon {
                            &self.toon_default_bg
                        } else if draw.use_proxy_box {
                            &self.default_white_bg
                        } else {
                            gpu_mesh
                                .base_color_bg
                                .as_ref()
                                .unwrap_or(&self.default_white_bg)
                        },
                        &[draw.mat_offset],
                    );
                    let draw_index_count = if draw.use_proxy_box {
                        pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            self.box_index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        self.box_index_count
                    } else {
                        pass.set_vertex_buffer(0, gpu_mesh.vertex_buffer.slice(..));
                        pass.set_index_buffer(
                            gpu_mesh.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        gpu_mesh.index_count
                    };
                    pass.draw_indexed(0..draw_index_count, 0, 0..1);
                    if draw.entity_is_toon || draw.presence_mode > 0.5 {
                        let outline_offset = if draw.entity_is_toon {
                            draw.mat_offset
                        } else {
                            0
                        };
                        pass.set_bind_group(1, &self.toon_default_bg, &[outline_offset]);
                        pass.set_pipeline(&self.toon_outline_pipeline);
                        pass.draw_indexed(0..draw_index_count, 0, 0..1);
                    }
                }
            }

            pass.set_vertex_buffer(0, self.box_vertex_buffer.slice(..));
            pass.set_index_buffer(self.box_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            if !self.draw_cache.pbs_box_draws.is_empty() {
                pass.set_pipeline(&self.pipeline);
                for &(uniform_offset, mat_offset, _) in &self.draw_cache.pbs_box_draws {
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                    pass.set_bind_group(1, &self.default_white_bg, &[mat_offset]);
                    pass.draw_indexed(0..self.box_index_count, 0, 0..1);
                }
                let mut outline_bound = false;
                for &(uniform_offset, _, presence_mode) in &self.draw_cache.pbs_box_draws {
                    if presence_mode > 0.5 {
                        if !outline_bound {
                            pass.set_pipeline(&self.toon_outline_pipeline);
                            pass.set_bind_group(1, &self.toon_default_bg, &[0]);
                            outline_bound = true;
                        }
                        pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                        pass.draw_indexed(0..self.box_index_count, 0, 0..1);
                    }
                }
            }
            if !self.draw_cache.toon_box_draws.is_empty() {
                pass.set_pipeline(&self.toon_pipeline);
                for &(uniform_offset, mat_offset, _) in &self.draw_cache.toon_box_draws {
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                    pass.set_bind_group(1, &self.toon_default_bg, &[mat_offset]);
                    pass.draw_indexed(0..self.box_index_count, 0, 0..1);
                }
                pass.set_pipeline(&self.toon_outline_pipeline);
                for &(uniform_offset, mat_offset, _) in &self.draw_cache.toon_box_draws {
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                    pass.set_bind_group(1, &self.toon_default_bg, &[mat_offset]);
                    pass.draw_indexed(0..self.box_index_count, 0, 0..1);
                }
            }
            if !self.draw_cache.remote_draws.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(1, &self.default_white_bg, &[0]);
                for &uniform_offset in &self.draw_cache.remote_draws {
                    pass.set_bind_group(0, &self.draw_uniforms.bind_group, &[uniform_offset]);
                    pass.draw_indexed(0..self.box_index_count, 0, 0..1);
                }
            }
        }
    }
}

/// Map co-editing SoftLease presence classification into `Uniforms::opacity[2]` (S10).
#[inline]
pub(crate) fn presence_outline_mode(
    kind: Option<crate::soft_lease_hint::CoeditPresenceKind>,
) -> f32 {
    match kind {
        None => 0.0,
        Some(crate::soft_lease_hint::CoeditPresenceKind::SelfEditing) => 1.0,
        Some(crate::soft_lease_hint::CoeditPresenceKind::PeerEditing) => 2.0,
    }
}

fn default_eye_pose() -> EntityPose {
    EntityPose {
        x: 0.0,
        y: DEFAULT_EYE_Y,
        z: 6.0,
        ..Default::default()
    }
}

/// Map local user_root id + wire + optional display freeze → FPS eye TRS (x0092).
///
/// Pure helper so unset / lerp / wire-fallback are unit-tested without constructing
/// full [`SharedState`]. Callers must not treat `wire` alone as view authority when a
/// freeze row exists.
fn resolve_user_root_display_pose(
    local_id: u32,
    wire: EntityPose,
    frame: Option<&crate::epoch_view::DisplayFrame>,
) -> EntityPose {
    if local_id == LOCAL_USER_ROOT_UNSET {
        return wire;
    }
    frame
        .and_then(|f| f.pose_for_entity(local_id))
        .map(|out| entity_pose_from_gpu_row(out, wire))
        .unwrap_or(wire)
}

/// Wire `Entity.holder` value corresponding to a `user_root` entity id, or `None` when unset / out of range (#558).
pub fn entity_holder_for_user_root(user_root_entity_id: u32) -> Option<u32> {
    if user_root_entity_id == LOCAL_USER_ROOT_UNSET
        || user_root_entity_id < alchemy_protocol::USER_ROOT_ENTITY_FIRST
    {
        return None;
    }
    let slot = user_root_entity_id - alchemy_protocol::USER_ROOT_ENTITY_FIRST;
    if slot >= alchemy_protocol::USER_ROOT_SLOTS_MAX as u32 {
        return None;
    }
    Some(alchemy_protocol::entity_holder_from_slot(slot as u8))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PendingLocalReconcileAction {
    None,
    Clear(u32),
    Push(u32, crate::owned_prediction::PredictionPose),
}

fn queue_grab_release_commit_into(
    q: &mut Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit>,
    entity_id: u32,
    start_xyz: [f64; 3],
    end_xyz: [f64; 3],
) {
    use crate::spatial_lens::inspector_edit::{
        has_dirty_pos_delta, GrabReleasePosCommit, GRAB_RELEASE_COMMIT_EPS_M,
    };
    if !has_dirty_pos_delta(start_xyz, end_xyz, GRAB_RELEASE_COMMIT_EPS_M) {
        return;
    }
    if let Some(pos) = q.iter().position(|r| r.entity_id == entity_id) {
        if has_dirty_pos_delta(q[pos].start_xyz, end_xyz, GRAB_RELEASE_COMMIT_EPS_M) {
            q[pos].end_xyz = end_xyz;
        } else {
            q.remove(pos);
        }
        return;
    }
    const MAX_PENDING_GRAB_COMMITS: usize = 16;
    if q.len() >= MAX_PENDING_GRAB_COMMITS {
        q.remove(0);
    }
    q.push(GrabReleasePosCommit {
        entity_id,
        start_xyz,
        end_xyz,
    });
}

fn drain_grab_release_commits_except_in(
    q: &mut Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit>,
    active_grab_entity_id: u32,
) -> Vec<crate::spatial_lens::inspector_edit::GrabReleasePosCommit> {
    if q.is_empty() {
        return Vec::new();
    }
    if active_grab_entity_id == 0 {
        return std::mem::take(q);
    }
    let mut ready = Vec::new();
    let mut keep = Vec::new();
    for item in q.drain(..) {
        if item.entity_id == active_grab_entity_id {
            keep.push(item);
        } else {
            ready.push(item);
        }
    }
    *q = keep;
    ready
}

fn resolve_local_acked_intent_seq(
    acked_intent_seq: &[u64],
    cached_room_ack: u64,
    local_holder: Option<u32>,
) -> Option<u64> {
    let holder = local_holder?;
    let slot = alchemy_protocol::entity_holder_slot(holder)?;
    if acked_intent_seq.is_empty() {
        (cached_room_ack != ACKED_INTENT_SEQ_UNSET).then_some(cached_room_ack)
    } else {
        acked_intent_seq.get(usize::from(slot)).copied()
    }
}

fn reconcile_held_step(
    owned: &mut crate::owned_prediction::OwnedPrediction,
    authority: &std::collections::HashMap<u32, crate::epoch_mirror::KinematicPose>,
    entity_holders: &std::collections::HashMap<u32, u32>,
    local_holder: Option<u32>,
    frame_tick: Option<u64>,
    acked_intent_seq: Option<u64>,
) -> PendingLocalReconcileAction {
    let Some(id) = owned.held_entity else {
        return PendingLocalReconcileAction::None;
    };
    let Some(p) = authority.get(&id).copied() else {
        owned.force_reject();
        return PendingLocalReconcileAction::Clear(id);
    };
    let auth =
        crate::owned_prediction::PredictionPose::xyz_quat(p.x, p.y, p.z, p.qx, p.qy, p.qz, p.qw);
    let wire_holder = entity_holders.get(&id).copied();
    match owned.reconcile_held_with_holder_and_ack(
        auth,
        wire_holder,
        local_holder,
        frame_tick,
        acked_intent_seq,
    ) {
        Some((_, crate::owned_prediction::ReconcileMode::Snap)) => {
            PendingLocalReconcileAction::Clear(id)
        }
        Some((pose, _)) => PendingLocalReconcileAction::Push(id, pose),
        None => PendingLocalReconcileAction::None,
    }
}

fn apply_pending_local_reconcile_action(
    pending_local: &crate::pending_local_ops::PendingLocalGate,
    action: PendingLocalReconcileAction,
) {
    match action {
        PendingLocalReconcileAction::None => {}
        PendingLocalReconcileAction::Clear(id) => pending_local.clear(id),
        PendingLocalReconcileAction::Push(id, pose) => pending_local.push_pose(id, pose),
    }
}

/// Hit only when cached anchor id still equals current `local_user_root`.
fn eye_cache_hit(cached: Option<(u32, EntityPose)>, current_id: u32) -> Option<EntityPose> {
    match cached {
        Some((id, pose)) if id == current_id => Some(pose),
        _ => None,
    }
}

/// Display TRS from frozen GPU row + wire color channels (x0091 / x0092 eye).
fn entity_pose_from_gpu_row(out: &crate::epoch_view::GpuEpochRow, wire: EntityPose) -> EntityPose {
    EntityPose {
        x: out.pos[0],
        y: out.pos[1],
        z: out.pos[2],
        qx: out.rot[0],
        qy: out.rot[1],
        qz: out.rot[2],
        qw: out.rot[3],
        sx: out.scale[0],
        sy: out.scale[1],
        sz: out.scale[2],
        r: wire.r,
        g: wire.g,
        b: wire.b,
        a: wire.a,
    }
}

/// Align `size` up to `alignment` (power of two, minimum 1).
#[inline]
pub(crate) fn align_uniform_stride(raw_size: usize, min_alignment: usize) -> u32 {
    let align = min_alignment.max(1);
    let rem = raw_size % align;
    let aligned = if rem == 0 {
        raw_size
    } else {
        raw_size + (align - rem)
    };
    aligned as u32
}

/// Pure CPU staging buffer for dynamic-offset [`Uniforms`] packing (testable without GPU; S23).
pub(crate) struct DrawUniformStaging {
    staging: Vec<u8>,
    stride: u32,
    slot_count: usize,
    max_slots: usize,
}

impl DrawUniformStaging {
    #[cfg(test)]
    pub(crate) fn new(min_alignment: usize, initial_capacity: usize) -> Self {
        Self::with_max_slots(min_alignment, initial_capacity, MAX_DRAW_UNIFORM_CAPACITY)
    }

    pub(crate) fn with_max_slots(
        min_alignment: usize,
        initial_capacity: usize,
        max_slots: usize,
    ) -> Self {
        let stride = align_uniform_stride(std::mem::size_of::<Uniforms>(), min_alignment);
        let max_slots = max_slots.clamp(1, MAX_DRAW_UNIFORM_CAPACITY);
        let init = initial_capacity.min(max_slots);
        Self {
            staging: Vec::with_capacity(init.saturating_mul(stride as usize)),
            stride,
            slot_count: 0,
            max_slots,
        }
    }

    #[inline]
    pub(crate) fn begin_pass(&mut self) {
        self.staging.clear();
        self.slot_count = 0;
    }

    /// Append one [`Uniforms`] block and return its dynamic byte offset, or `None` if capped.
    #[inline]
    pub(crate) fn push(&mut self, uniforms: &Uniforms) -> Option<u32> {
        if self.slot_count >= self.max_slots {
            return None;
        }
        let slot_idx = self.slot_count;
        let offset = (slot_idx as u32).checked_mul(self.stride)?;
        let bytes = bytemuck::bytes_of(uniforms);
        self.staging.extend_from_slice(bytes);
        let pad = (self.stride as usize).saturating_sub(bytes.len());
        if pad > 0 {
            self.staging.resize(self.staging.len() + pad, 0);
        }
        self.slot_count += 1;
        Some(offset)
    }

    #[inline]
    pub(crate) fn slot_count(&self) -> usize {
        self.slot_count
    }

    #[inline]
    pub(crate) fn stride(&self) -> u32 {
        self.stride
    }

    #[inline]
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.staging
    }

    #[inline]
    #[cfg(test)]
    pub(crate) fn byte_capacity(&self) -> usize {
        self.staging.capacity()
    }
}

/// Single dynamic-offset uniform buffer + bind group shared across all draws in a pass (S23).
struct DrawUniformPool {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    staging: DrawUniformStaging,
    capacity: usize,
}

impl DrawUniformPool {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
        initial_capacity: usize,
    ) -> Self {
        let limits = device.limits();
        let min_align = limits.min_uniform_buffer_offset_alignment.max(256) as usize;
        let stride = align_uniform_stride(std::mem::size_of::<Uniforms>(), min_align);
        let max_by_device = (limits.max_buffer_size / u64::from(stride))
            .min(MAX_DRAW_UNIFORM_CAPACITY as u64) as usize;
        let max_slots = max_by_device.max(1);
        let cap = initial_capacity.clamp(1, max_slots);
        let staging = DrawUniformStaging::with_max_slots(min_align, cap, max_slots);
        let buffer = Self::create_buffer(device, cap, staging.stride());
        let bind_group =
            make_draw_bind_group(device, layout, &buffer, epoch_out, "draw-uniforms-pool-bg");
        Self {
            buffer,
            bind_group,
            staging,
            capacity: cap,
        }
    }

    fn create_buffer(device: &wgpu::Device, capacity: usize, stride: u32) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("draw-uniforms-pool"),
            size: (capacity as u64) * u64::from(stride),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn rebuild_bind_group(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
    ) {
        self.bind_group = make_draw_bind_group(
            device,
            layout,
            &self.buffer,
            epoch_out,
            "draw-uniforms-pool-bg",
        );
    }

    #[inline]
    fn begin_pass(&mut self) {
        self.staging.begin_pass();
    }

    #[inline]
    fn push(&mut self, uniforms: &Uniforms) -> Option<u32> {
        self.staging.push(uniforms)
    }

    fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        epoch_out: &wgpu::Buffer,
    ) {
        let needed = self.staging.slot_count();
        if needed == 0 {
            return;
        }
        if needed > self.capacity {
            let new_cap = needed.next_power_of_two().min(self.staging.max_slots);
            self.buffer = Self::create_buffer(device, new_cap, self.staging.stride());
            self.capacity = new_cap;
            self.rebuild_bind_group(device, layout, epoch_out);
        }
        queue.write_buffer(&self.buffer, 0, self.staging.bytes());
    }
}

struct PreparedMeshDraw {
    pose_idx: usize,
    uniform_offset: u32,
    entity_is_toon: bool,
    mat_offset: u32,
    use_proxy_box: bool,
    presence_mode: f32,
}

#[derive(Default)]
struct DrawFrameCache {
    mesh_poses: Vec<(u32, String, EntityPose)>,
    box_poses: Vec<(u32, EntityPose, f32)>,
    remote_poses: Vec<(u32, EntityPose)>,
    mesh_draws: Vec<PreparedMeshDraw>,
    pbs_box_draws: Vec<(u32, u32, f32)>,
    toon_box_draws: Vec<(u32, u32, f32)>,
    remote_draws: Vec<u32>,
}

fn make_draw_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    epoch_out: &wgpu::Buffer,
    label: &str,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: uniform,
                    offset: 0,
                    size: std::num::NonZeroU64::new(std::mem::size_of::<Uniforms>() as u64),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: epoch_out.as_entire_binding(),
            },
        ],
    })
}

/// Axis-aligned unit cube centered at origin (half-extent 0.5 → scale by 2*half).
fn unit_cube_mesh() -> (Vec<MeshVertex>, Vec<u32>) {
    let cube = crate::mesh::unit_cube_cpu_mesh();
    let vertices = cube
        .positions
        .iter()
        .enumerate()
        .map(|(i, &position)| MeshVertex {
            position,
            normal: cube.normals[i],
            tangent: cube.tangents[i],
            uv0: cube.uv0[i],
        })
        .collect();
    (vertices, cube.indices)
}

pub fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

pub async fn create_wgpu_for_window(
    window: Arc<Window>,
) -> Result<(
    wgpu::Instance,
    wgpu::Surface<'static>,
    wgpu::Adapter,
    wgpu::Device,
    wgpu::Queue,
    wgpu::SurfaceConfiguration,
    wgpu::TextureFormat,
)> {
    let size = window.inner_size();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN | wgpu::Backends::DX12 | wgpu::Backends::METAL,
        ..Default::default()
    });
    let surface = instance.create_surface(window.clone())?;
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        })
        .await
        .context("no wgpu adapter")?;
    let (device, queue) = adapter
        .request_device(
            &wgpu::DeviceDescriptor {
                label: Some("alchemy-client"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: Default::default(),
            },
            None,
        )
        .await
        .context("request_device")?;

    let caps = surface.get_capabilities(&adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .unwrap_or(caps.formats[0]);

    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: size.width.max(1),
        height: size.height.max(1),
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
    };
    surface.configure(&device, &config);
    Ok((instance, surface, adapter, device, queue, config, format))
}

#[cfg(test)]
mod uniforms_layout_tests {
    use super::Uniforms;

    #[test]
    fn uniforms_match_wgsl_uniform_stride() {
        // view_proj(64)+color(16)+scale_mul+pack(16)+extra_rot(16)+model(64)+opacity(16)+camera_pos(16)
        assert_eq!(std::mem::size_of::<Uniforms>(), 208);
        assert_eq!(std::mem::align_of::<Uniforms>(), 4);
        assert_eq!(std::mem::offset_of!(Uniforms, camera_pos), 192);
    }

    #[test]
    fn camera_pos_falls_back_to_origin_on_non_finite() {
        let u_valid = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_camera_pos(glam::Vec3::new(1.0, 2.0, -3.0));
        assert_eq!(u_valid.camera_pos, [1.0, 2.0, -3.0, 0.0]);

        let u_nan = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_camera_pos(glam::Vec3::new(f32::NAN, 1.0, 0.0));
        assert_eq!(u_nan.camera_pos, [0.0, 0.0, 0.0, 0.0]);

        let u_inf = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_camera_pos(glam::Vec3::new(0.0, f32::INFINITY, 0.0));
        assert_eq!(u_inf.camera_pos, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn mesh_vertex_layout_matches_wgsl_attributes() {
        // position(12) + normal(12) + tangent(16) + uv0(8) = 48 bytes
        assert_eq!(std::mem::size_of::<super::MeshVertex>(), 48);
        assert_eq!(std::mem::align_of::<super::MeshVertex>(), 4);
        assert_eq!(std::mem::offset_of!(super::MeshVertex, position), 0);
        assert_eq!(std::mem::offset_of!(super::MeshVertex, normal), 12);
        assert_eq!(std::mem::offset_of!(super::MeshVertex, tangent), 24);
        assert_eq!(std::mem::offset_of!(super::MeshVertex, uv0), 40);
    }

    #[test]
    fn unit_cube_mesh_has_per_face_normals() {
        let (verts, indices) = super::unit_cube_mesh();
        assert_eq!(verts.len(), 24);
        assert_eq!(indices.len(), 36);
        for v in &verts {
            let n = v.normal;
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-5, "non-unit normal: {n:?}");
        }
    }

    #[test]
    fn encode_srgb_and_opacity_flags_are_independent() {
        let u = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_encode_srgb(true)
            .with_opacity(0.4);
        assert!((u.opacity[0] - 0.4).abs() < 1e-6);
        assert!((u.opacity[1] - 1.0).abs() < 1e-6);

        let u2 = u.with_encode_srgb(false);
        assert!((u2.opacity[0] - 0.4).abs() < 1e-6);
        assert!((u2.opacity[1] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn srgb_rgba_to_linear_handles_boundaries_and_non_finite() {
        let black = super::srgb_rgba_to_linear([0.0, 0.0, 0.0, 1.0]);
        assert_eq!(black, [0.0, 0.0, 0.0, 1.0]);

        let white = super::srgb_rgba_to_linear([1.0, 1.0, 1.0, 0.5]);
        assert!((white[0] - 1.0).abs() < 1e-6);
        assert!((white[1] - 1.0).abs() < 1e-6);
        assert!((white[2] - 1.0).abs() < 1e-6);
        assert!((white[3] - 0.5).abs() < 1e-6);

        // Mid-gray 0.5 in sRGB is ~0.214041 in Linear (not 0.5).
        let mid = super::srgb_rgba_to_linear([0.5, 0.5, 0.5, 1.0]);
        assert!((mid[0] - 0.214_041_14).abs() < 1e-5);

        let bad = super::srgb_rgba_to_linear([f32::NAN, -1.0, 2.0, f32::INFINITY]);
        assert_eq!(bad[0], 0.0);
        assert_eq!(bad[1], 0.0);
        assert!((bad[2] - 1.0).abs() < 1e-6);
        assert_eq!(bad[3], 1.0);
    }

    /// The world shader must stay valid WGSL (no device needed): catches layout / syntax slips in
    /// the `opacity` dither without a GPU.
    #[test]
    fn world_shader_parses_and_validates() {
        use wgpu::naga::{
            front::wgsl,
            valid::{Capabilities, ValidationFlags, Validator},
        };
        let module = wgsl::parse_str(include_str!("shader.wgsl")).expect("shader.wgsl parses");
        Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&module)
            .expect("shader.wgsl validates");
    }

    /// Standard Toon + Outline shader (R1-3) must stay valid WGSL and share `@group(0)` and
    /// `@group(2)` (`FrameLights`) bindings verbatim with PBS (`shader.wgsl`).
    #[test]
    fn toon_shader_parses_and_shares_frame_lights_bindings() {
        use std::collections::BTreeSet;
        use wgpu::naga::{
            front::wgsl,
            valid::{Capabilities, ValidationFlags, Validator},
        };
        let pbs = wgsl::parse_str(include_str!("shader.wgsl")).expect("shader.wgsl parses");
        let toon =
            wgsl::parse_str(include_str!("shader_toon.wgsl")).expect("shader_toon.wgsl parses");
        Validator::new(ValidationFlags::all(), Capabilities::all())
            .validate(&toon)
            .expect("shader_toon.wgsl validates");

        let entry_names: BTreeSet<&str> =
            toon.entry_points.iter().map(|e| e.name.as_str()).collect();
        for expected in ["vs_main", "fs_toon", "vs_outline", "fs_outline"] {
            assert!(
                entry_names.contains(expected),
                "shader_toon.wgsl missing entry point `{expected}`"
            );
        }

        let shared_bindings = |m: &wgpu::naga::Module| -> BTreeSet<(u32, u32, String)> {
            m.global_variables
                .iter()
                .filter_map(|(_, gv)| {
                    let b = gv.binding.as_ref()?;
                    if b.group == 0 || b.group == 2 {
                        Some((b.group, b.binding, format!("{:?}", gv.space)))
                    } else {
                        None
                    }
                })
                .collect()
        };
        assert_eq!(
            shared_bindings(&pbs),
            shared_bindings(&toon),
            "PBS and Toon must share @group(0) and @group(2) (FrameLights) bindings & address spaces"
        );
    }

    #[test]
    fn opacity_defaults_to_opaque_and_is_clamped_fail_closed() {
        use glam::Mat4;
        let base = Uniforms::with_model(Mat4::IDENTITY, Mat4::IDENTITY, [1.0; 4]);
        assert_eq!(base.opacity[0], 1.0);
        assert_eq!(base.with_opacity(0.25).opacity[0], 0.25);
        assert_eq!(base.with_opacity(7.0).opacity[0], 1.0);
        assert_eq!(base.with_opacity(-1.0).opacity[0], 0.0);
        assert_eq!(base.with_opacity(f32::NAN).opacity[0], 0.0, "NaN hides");
    }
}

#[cfg(test)]
mod draw_safe_pose_tests {
    use glam::Vec3;

    use super::{scale_mul_draw_safe, EntityPose};

    #[test]
    fn default_pose_is_draw_safe() {
        assert!(EntityPose::default().is_draw_safe());
    }

    #[test]
    fn rejects_non_finite_translation() {
        let mut p = EntityPose::default();
        p.y = f32::NAN;
        assert!(!p.is_draw_safe());
        p.y = f32::INFINITY;
        assert!(!p.is_draw_safe());
    }

    #[test]
    fn rejects_non_finite_rotation_or_scale() {
        let mut p = EntityPose::default();
        p.qw = f32::NAN;
        assert!(!p.is_draw_safe());
        p = EntityPose::default();
        p.sx = f32::NAN;
        assert!(!p.is_draw_safe());
    }

    #[test]
    fn rejects_runaway_translation_and_scale() {
        let mut p = EntityPose::default();
        p.x = 1.0e5;
        assert!(!p.is_draw_safe());
        p = EntityPose::default();
        p.sx = 1.0e4;
        assert!(!p.is_draw_safe());
    }

    #[test]
    fn zero_wire_scale_is_treated_as_identity_and_safe() {
        let mut p = EntityPose::default();
        p.sx = 0.0;
        p.sy = 0.0;
        p.sz = 0.0;
        assert!(p.is_draw_safe());
    }

    #[test]
    fn scale_mul_gate_rejects_non_finite_and_runaway() {
        assert!(scale_mul_draw_safe(Vec3::splat(0.5)));
        assert!(!scale_mul_draw_safe(Vec3::splat(f32::NAN)));
        assert!(!scale_mul_draw_safe(Vec3::splat(1.0e4)));
    }
}

#[cfg(test)]
mod pending_world_mesh_tests {
    use super::PendingWorldMeshState;
    use crate::mesh::CpuMesh;

    fn tiny_mesh(radius: f32) -> CpuMesh {
        CpuMesh {
            positions: vec![[0.0, 0.0, 0.0]],
            normals: vec![crate::mesh::DEFAULT_NORMAL],
            tangents: vec![crate::mesh::DEFAULT_TANGENT],
            uv0: vec![[0.0, 0.0]],
            indices: vec![0, 0, 0],
            base_color: None,
            radius,
        }
    }

    #[test]
    fn upsert_keeps_sibling_blake3() {
        let mut state = PendingWorldMeshState::empty_shell();
        assert!(state.empty_shell);
        state.upsert("aa".into(), tiny_mesh(1.0));
        state.upsert("bb".into(), tiny_mesh(2.0));
        assert!(!state.empty_shell);
        assert_eq!(state.meshes.len(), 2);
        assert!((state.meshes["aa"].radius - 1.0).abs() < 1e-6);
        assert!((state.meshes["bb"].radius - 2.0).abs() < 1e-6);
    }

    #[test]
    fn clear_to_empty_shell_drops_all() {
        let mut state = PendingWorldMeshState::default();
        state.upsert("aa".into(), tiny_mesh(1.0));
        state.clear_to_empty_shell();
        assert!(state.empty_shell);
        assert!(state.meshes.is_empty());
    }

    #[test]
    fn clear_meshes_keep_session_shows_floor_path() {
        let mut state = PendingWorldMeshState::empty_shell();
        state.upsert("aa".into(), tiny_mesh(1.0));
        state.clear_meshes_keep_session();
        assert!(!state.empty_shell);
        assert!(state.meshes.is_empty());
    }

    #[test]
    fn s16_pending_world_mesh_over_budget_falls_back_to_cube() {
        let mut state = PendingWorldMeshState::empty_shell();
        state.budget = crate::asset_decode_budget::RoomAssetBudgetTracker::with_caps(
            10, 100, 1_000_000, 1_000_000,
        );
        // Tiny mesh (1 vertex <= 10) is accepted as-is.
        assert!(state
            .upsert_with_budget("ok".into(), tiny_mesh(1.5))
            .is_none());
        assert_eq!(state.meshes["ok"].positions.len(), 1);

        // Oversized mesh (20 vertices > 10) falls back to the placeholder unit cube.
        let mut heavy = tiny_mesh(2.0);
        heavy.positions = vec![[0.0; 3]; 20];
        let fallback_reason = state.upsert_with_budget("heavy".into(), heavy);
        assert!(fallback_reason.is_some());
        let fallback = &state.meshes["heavy"];
        let cube = crate::mesh::placeholder_error_mesh();
        assert_eq!(fallback.positions.len(), cube.positions.len());
        assert_eq!(fallback.indices.len(), cube.indices.len());
    }
}

#[cfg(test)]
mod eye_display_tests {
    use std::sync::Arc;

    use alchemy_shared_sim::bridge::EpochFaces;
    use alchemy_shared_sim::{EpochSheet, WorldTransformf64};

    use super::{
        default_eye_pose, eye_cache_hit, resolve_user_root_display_pose, EntityPose,
        LOCAL_USER_ROOT_UNSET,
    };
    use crate::epoch_mirror::{published_instant, EPOCH_FRAME_PERIOD};
    use crate::epoch_view::build_display_frame;

    fn mid_alpha_frame(entity_id: u32) -> Arc<crate::epoch_view::DisplayFrame> {
        let mut prev = EpochSheet::with_capacity(1);
        let h = prev.alloc_row();
        prev.owner_scope[h.row_id as usize] = entity_id;
        prev.set_transform(h.row_id, WorldTransformf64::identity_at([0.0, 1.6, 0.0]))
            .unwrap();
        let mut curr = prev.clone();
        curr.set_transform(h.row_id, WorldTransformf64::identity_at([10.0, 1.6, 0.0]))
            .unwrap();

        let published_at_ns = 10_000_000u64;
        let faces = Arc::new(EpochFaces {
            prev: Arc::new(prev),
            curr: Arc::new(curr),
            published_at_ns,
        });
        let now = published_instant(published_at_ns).unwrap() + EPOCH_FRAME_PERIOD / 2;
        let frame = build_display_frame(faces, now);
        assert!((frame.alpha - 0.5).abs() < 0.05, "alpha={}", frame.alpha);
        frame
    }

    #[test]
    fn eye_trs_follows_display_lerp_not_wire_curr() {
        let frame = mid_alpha_frame(7);
        let wire = EntityPose {
            x: 10.0,
            y: 1.6,
            z: 0.0,
            r: 0.25,
            ..Default::default()
        };
        let eye = resolve_user_root_display_pose(7, wire, Some(&frame));
        assert!(
            (eye.x - 5.0).abs() < 0.15,
            "eye should be mid Prev/Curr, got {}",
            eye.x
        );
        assert!(
            (eye.x - wire.x).abs() > 1.0,
            "eye must not equal wire Curr alone"
        );
        assert_eq!(eye.r, wire.r, "color stays on wire");
    }

    #[test]
    fn unset_local_user_root_keeps_default_eye_wire() {
        let frame = mid_alpha_frame(7);
        let wire = default_eye_pose();
        let eye = resolve_user_root_display_pose(LOCAL_USER_ROOT_UNSET, wire, Some(&frame));
        assert_eq!(eye, wire);
        assert!((eye.y - 1.6).abs() < 1e-5);
        assert!((eye.z - 6.0).abs() < 1e-5);
    }

    #[test]
    fn missing_display_row_falls_back_to_wire() {
        let frame = mid_alpha_frame(7);
        let wire = EntityPose {
            x: 3.0,
            y: 1.6,
            z: 9.0,
            ..Default::default()
        };
        let eye = resolve_user_root_display_pose(99, wire, Some(&frame));
        assert_eq!(eye, wire);
    }

    #[test]
    fn no_frame_falls_back_to_wire() {
        let wire = EntityPose {
            x: 1.0,
            y: 2.0,
            z: 3.0,
            ..Default::default()
        };
        let eye = resolve_user_root_display_pose(7, wire, None);
        assert_eq!(eye, wire);
    }

    #[test]
    fn eye_cache_hit_requires_matching_anchor_id() {
        let pose = EntityPose {
            x: 4.0,
            y: 1.6,
            z: 2.0,
            ..Default::default()
        };
        assert_eq!(eye_cache_hit(Some((7, pose)), 7), Some(pose));
        assert_eq!(eye_cache_hit(Some((7, pose)), 8), None);
        assert_eq!(eye_cache_hit(None, 7), None);
    }

    /// XR / Desktop contract: freeze before reading eye (regression lock on source order).
    /// x0120: display freeze lives in `XrFrameCore::step` (not OpenXR I/O).
    #[test]
    fn xr_session_freezes_before_user_root_pose() {
        let src = include_str!("surface/xr/core.rs");
        let freeze = src
            .find("shared.begin_display_frame();")
            .expect("begin_display_frame call");
        let eye = src
            .find("shared.user_root_pose();")
            .expect("user_root_pose call");
        assert!(
            freeze < eye,
            "begin_display_frame must precede user_root_pose (x0092 floor/Grab same snap)"
        );
    }

    /// Leave helper must clear yaw/pitch so re-Join starts at default facing (#327).
    #[test]
    fn reset_camera_look_clears_yaw_pitch() {
        use std::sync::Mutex;

        use super::{reset_camera_look, CameraLook};

        let look = Mutex::new(CameraLook {
            yaw: 1.25,
            pitch: -0.4,
        });
        reset_camera_look(&look);
        let cleared = look.lock().expect("look lock");
        assert_eq!(cleared.yaw, 0.0);
        assert_eq!(cleared.pitch, 0.0);
    }

    /// Wiring: `leave_room_local` must call the helper (behavior covered above).
    #[test]
    fn leave_room_local_calls_reset_camera_look() {
        let src = include_str!("scene.rs");
        let leave = src
            .find("pub fn leave_room_local(&self)")
            .expect("leave_room_local");
        let call = src[leave..]
            .find("reset_camera_look(&self.look)")
            .expect("reset_camera_look call inside leave_room_local");
        let next_fn = src[leave + 1..].find("\n    pub fn ").unwrap_or(usize::MAX);
        assert!(
            call < next_fn,
            "leave_room_local must call reset_camera_look(&self.look) (#327)"
        );
    }

    /// Wiring (x0151): Leave stops the voice threads and frees the report ring
    /// (`VoiceRuntime::on_room_left` behavior is covered in `voice_control` / `bus::audio`).
    #[test]
    fn leave_room_local_ends_voice() {
        let src = include_str!("scene.rs");
        let leave = src
            .find("pub fn leave_room_local(&self)")
            .expect("leave_room_local");
        let call = src[leave..]
            .find("self.voice.on_room_left()")
            .expect("voice.on_room_left call inside leave_room_local");
        let next_fn = src[leave + 1..].find("\n    pub fn ").unwrap_or(usize::MAX);
        assert!(
            call < next_fn,
            "leave_room_local must call self.voice.on_room_left() (x0151)"
        );
    }

    /// Wiring (x0151): the rotation flag that keeps voice unarmed between the Manifest accepting
    /// a new host generation and the Intent session renewal is lowered by the reset and by Leave,
    /// and raised by the Manifest apply.
    #[test]
    fn host_rotation_flag_is_raised_by_manifest_and_lowered_by_reset_and_leave() {
        let scene = include_str!("scene.rs");
        for (name, marker) in [
            (
                "reset_for_host_generation",
                "pub fn reset_for_host_generation(&self)",
            ),
            ("leave_room_local", "pub fn leave_room_local(&self)"),
        ] {
            let start = scene.find(marker).expect(name);
            let end = scene[start + 1..]
                .find("\n    pub fn ")
                .map_or(scene.len(), |n| start + 1 + n);
            assert!(
                scene[start..end].contains("host_rotation_in_flight"),
                "{name} must lower host_rotation_in_flight (x0151)"
            );
        }
        let manifest = include_str!("bus/manifest.rs");
        assert!(
            manifest.contains("host_rotation_in_flight"),
            "Manifest apply must raise host_rotation_in_flight on a generation change (x0151)"
        );
    }
}

/// Merge sparse `SceneStore` shape/mesh/grab definitions into `box_defs` and `scene_meshes` (S12).
///
/// Follows the same priority as `ManifestIndex` (valid 64-hex `BLAKE3` wins over `HALF_EXTENT`).
/// When `store` is non-empty, entities that are trashed or no longer present in `store`
/// (e.g., `SessionRecycled` on a fresh `RoomSnapshot`) are removed from both projections.
/// Returns the first live mesh entity id if any.
pub(crate) fn project_render_defs_from_scene_store(
    store: &alchemy_shared_sim::SceneStore,
    box_defs: &mut BoxDefs,
    scene_meshes: &mut Vec<(u32, String)>,
) -> Option<u32> {
    if !store.is_empty() {
        box_defs.half_extents.retain(|&eid, _| store.is_live(eid));
        box_defs.grabbable.retain(|&eid| store.is_live(eid));
        scene_meshes.retain(|(eid, _)| store.is_live(*eid));
    }

    let mut ids: Vec<u32> = store.entity_ids().to_vec();
    ids.sort_unstable();

    for eid in ids {
        if eid == 0 || alchemy_protocol::scene_entry_is_user_root(eid) {
            continue;
        }
        if store.is_trashed(eid) || !store.is_live(eid) {
            box_defs.half_extents.remove(&eid);
            box_defs.grabbable.remove(&eid);
            scene_meshes.retain(|(id, _)| *id != eid);
            continue;
        }
        if let Some(hex) = store.node_blake3_hex(eid) {
            box_defs.half_extents.remove(&eid);
            box_defs.grabbable.remove(&eid);
            if let Some((_, existing)) = scene_meshes.iter_mut().find(|(id, _)| *id == eid) {
                *existing = hex;
            } else {
                scene_meshes.push((eid, hex));
            }
        } else if let Some(he) = store.node_half_extent(eid) {
            box_defs.half_extents.insert(eid, he);
            if alchemy_protocol::scene_entry_grabbable(store.node_flags(eid)) {
                box_defs.grabbable.insert(eid);
            } else {
                box_defs.grabbable.remove(&eid);
            }
        }
    }

    scene_meshes.first().map(|(id, _)| *id)
}

#[cfg(test)]
mod refresh_aead_tests {
    use super::{
        clear_pending_unless_newer, commit_pending_into_live, refresh_aead_action,
        take_pending_if_grace_expired, PendingRoomAead, RefreshAeadAction,
    };
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn epoch_zero_to_one_prepares_pending() {
        assert_eq!(
            refresh_aead_action(0, 1, false),
            RefreshAeadAction::PreparePending
        );
    }

    #[test]
    fn epoch_gap_greater_than_one_is_key_stale() {
        assert_eq!(
            refresh_aead_action(0, 2, false),
            RefreshAeadAction::KeyStale
        );
        assert_eq!(
            refresh_aead_action(3, 5, false),
            RefreshAeadAction::KeyStale
        );
    }

    #[test]
    fn epoch_advance_while_hard_stale_stays_key_stale() {
        assert_eq!(refresh_aead_action(0, 1, true), RefreshAeadAction::KeyStale);
    }

    #[test]
    fn same_epoch_commits_when_not_stale() {
        assert_eq!(refresh_aead_action(3, 3, false), RefreshAeadAction::Commit);
    }

    #[test]
    fn same_epoch_does_not_clear_stale() {
        assert_eq!(
            refresh_aead_action(3, 3, true),
            RefreshAeadAction::IgnoreWhileStale
        );
    }

    #[test]
    fn backward_epoch_is_ignored() {
        assert_eq!(
            refresh_aead_action(5, 4, false),
            RefreshAeadAction::IgnoreBackward
        );
    }

    #[test]
    fn commit_pending_requires_bus_and_live_key() {
        let key = Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]);
        let mut pending = Some(PendingRoomAead {
            key: Arc::clone(&key),
            epoch: 4,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        let mut live = None;
        assert!(
            commit_pending_into_live(&mut live, &mut pending, 4, true).is_none(),
            "Refuse write-back after Leave cleared live"
        );
        assert!(pending.is_some(), "pending must survive failed commit");

        live = Some(Arc::new([1u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]));
        assert!(
            commit_pending_into_live(&mut live, &mut pending, 4, false).is_none(),
            "Refuse when room bus is down"
        );
        assert!(pending.is_some());
    }

    #[test]
    fn commit_pending_clears_only_after_live_update() {
        let new_key = Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]);
        let mut live = Some(Arc::new([1u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]));
        let mut pending = Some(PendingRoomAead {
            key: Arc::clone(&new_key),
            epoch: 4,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        let (installed, epoch) =
            commit_pending_into_live(&mut live, &mut pending, 4, true).expect("commit");
        assert_eq!(epoch, 4);
        assert_eq!(installed.as_ref(), new_key.as_ref());
        assert_eq!(live.as_ref().map(|k| k.as_ref()), Some(new_key.as_ref()));
        assert!(pending.is_none());
    }

    #[test]
    fn commit_pending_rejects_epoch_mismatch_without_clearing() {
        let mut live = Some(Arc::new([1u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]));
        let mut pending = Some(PendingRoomAead {
            key: Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 4,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        assert!(commit_pending_into_live(&mut live, &mut pending, 3, true).is_none());
        assert!(pending.is_some());
    }

    #[test]
    fn same_epoch_commit_keeps_newer_pending() {
        let mut pending = Some(PendingRoomAead {
            key: Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 5,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        clear_pending_unless_newer(&mut pending, 4);
        assert_eq!(
            pending.as_ref().map(|p| p.epoch),
            Some(5),
            "same-epoch Commit must not wipe pending ahead of live (x00d5 §8)"
        );

        clear_pending_unless_newer(&mut pending, 5);
        assert!(
            pending.is_none(),
            "equal epoch may clear (stash already applied)"
        );

        pending = Some(PendingRoomAead {
            key: Arc::new([8u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 3,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        clear_pending_unless_newer(&mut pending, 4);
        assert!(
            pending.is_none(),
            "stale pending behind commit epoch is cleared"
        );
    }

    #[test]
    fn grace_expired_takes_pending_once() {
        let mut pending = Some(PendingRoomAead {
            key: Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 7,
            deadline: Instant::now() - Duration::from_secs(1),
        });
        assert_eq!(
            take_pending_if_grace_expired(&mut pending, Instant::now()),
            Some(7)
        );
        assert!(pending.is_none());
        assert_eq!(
            take_pending_if_grace_expired(&mut pending, Instant::now()),
            None,
            "second poll must not KeyStale after commit already cleared pending"
        );
    }

    #[test]
    fn grace_not_expired_keeps_pending() {
        let mut pending = Some(PendingRoomAead {
            key: Arc::new([9u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]),
            epoch: 7,
            deadline: Instant::now() + Duration::from_secs(60),
        });
        assert_eq!(
            take_pending_if_grace_expired(&mut pending, Instant::now()),
            None
        );
        assert!(pending.is_some());
    }

    #[test]
    fn entity_holder_for_user_root_maps_valid_slots_and_rejects_unset_or_oob() {
        use super::{entity_holder_for_user_root, LOCAL_USER_ROOT_UNSET};
        use alchemy_protocol::{
            entity_holder_from_slot, USER_ROOT_ENTITY_FIRST, USER_ROOT_SLOTS_MAX,
        };
        assert_eq!(entity_holder_for_user_root(LOCAL_USER_ROOT_UNSET), None);
        assert_eq!(entity_holder_for_user_root(0), None);
        assert_eq!(
            entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST - 1),
            None
        );
        assert_eq!(
            entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST),
            Some(entity_holder_from_slot(0))
        );
        let last_slot = (USER_ROOT_SLOTS_MAX - 1) as u8;
        assert_eq!(
            entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST + u32::from(last_slot)),
            Some(entity_holder_from_slot(last_slot))
        );
        assert_eq!(
            entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST + USER_ROOT_SLOTS_MAX as u32),
            None
        );
    }

    #[test]
    fn reconcile_held_step_wires_local_root_holders_tick_dedup_and_pending_local() {
        use super::{
            apply_pending_local_reconcile_action, entity_holder_for_user_root, reconcile_held_step,
            PendingLocalReconcileAction,
        };
        use crate::epoch_mirror::KinematicPose;
        use crate::owned_prediction::{OwnedPrediction, PredictionPose};
        use crate::pending_local_ops::PendingLocalGate;
        use alchemy_protocol::{
            entity_holder_from_slot, ENTITY_HOLDER_NONE, USER_ROOT_ENTITY_FIRST,
        };

        let local_holder = entity_holder_for_user_root(USER_ROOT_ENTITY_FIRST + 2);
        let mine = entity_holder_from_slot(2);
        let other = entity_holder_from_slot(5);
        assert_eq!(local_holder, Some(mine));

        let mut owned = OwnedPrediction::new();
        owned.reject_grace_frames = 1;
        let pending = PendingLocalGate::new();

        let pred = PredictionPose::xyz(4.0, 1.0, 0.0);
        assert!(owned.begin_held(42, pred));
        pending.push_pose(42, pred);

        let auth = std::collections::HashMap::from([(
            42,
            KinematicPose {
                x: 0.0,
                y: 0.0,
                z: 0.0,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
            },
        )]);

        // Same net tick arriving across 5 cells while wire_holder == NONE consumes only 1 grace frame.
        let unheld_holders = std::collections::HashMap::from([(42, ENTITY_HOLDER_NONE)]);
        for _ in 0..5 {
            owned.predict_held(42, pred);
            let act = reconcile_held_step(
                &mut owned,
                &auth,
                &unheld_holders,
                local_holder,
                Some(10),
                None,
            );
            assert_eq!(act, PendingLocalReconcileAction::Push(42, pred));
            apply_pending_local_reconcile_action(&pending, act);
            assert!(pending.display_override(42).is_some());
            assert!(!owned.has_pending_reject());
        }
        assert_eq!(owned.held_auth_frames, 1);

        // Subsequent ticks far from authority while wire holder == mine -> Keep + pending_local kept.
        let mine_holders = std::collections::HashMap::from([(42, mine)]);
        for tick in 11..=14 {
            owned.predict_held(42, pred);
            let act = reconcile_held_step(
                &mut owned,
                &auth,
                &mine_holders,
                local_holder,
                Some(tick),
                None,
            );
            assert_eq!(act, PendingLocalReconcileAction::Push(42, pred));
            apply_pending_local_reconcile_action(&pending, act);
            assert!(pending.display_override(42).is_some());
            assert!(!owned.has_pending_reject());
        }

        // Another slot takes ownership -> Snap + Clear pending_local immediately.
        let other_holders = std::collections::HashMap::from([(42, other)]);
        let act = reconcile_held_step(
            &mut owned,
            &auth,
            &other_holders,
            local_holder,
            Some(15),
            None,
        );
        assert_eq!(act, PendingLocalReconcileAction::Clear(42));
        apply_pending_local_reconcile_action(&pending, act);
        assert!(pending.display_override(42).is_none());
        assert!(owned.take_grab_rejected());

        // Missing authority entity -> force_reject + Clear pending_local.
        assert!(owned.begin_held(99, pred));
        pending.push_pose(99, pred);
        let act = reconcile_held_step(
            &mut owned,
            &auth,
            &mine_holders,
            local_holder,
            Some(16),
            None,
        );
        assert_eq!(act, PendingLocalReconcileAction::Clear(99));
        apply_pending_local_reconcile_action(&pending, act);
        assert!(pending.display_override(99).is_none());
        assert!(owned.take_grab_rejected());
    }

    #[test]
    fn grab_release_queue_merges_evicts_and_excludes_active_entity() {
        use super::{drain_grab_release_commits_except_in, queue_grab_release_commit_into};
        let mut q = Vec::new();
        // Unmoved delta within epsilon is ignored.
        queue_grab_release_commit_into(&mut q, 10, [1.0, 2.0, 3.0], [1.0, 2.0 + 1e-5, 3.0]);
        assert!(q.is_empty());

        // Same entity overwrite updates end_xyz; active entity stays queued during drain.
        queue_grab_release_commit_into(&mut q, 10, [1.0, 2.0, 3.0], [2.0, 2.0, 3.0]);
        queue_grab_release_commit_into(&mut q, 10, [2.0, 2.0, 3.0], [3.0, 2.0, 3.0]);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].end_xyz, [3.0, 2.0, 3.0]);
        assert!(drain_grab_release_commits_except_in(&mut q, 10).is_empty());
        assert_eq!(q.len(), 1);

        // Moving back to original start_xyz removes the pending entry.
        queue_grab_release_commit_into(&mut q, 10, [3.0, 2.0, 3.0], [1.0, 2.0, 3.0]);
        assert!(q.is_empty(), "returning to start_xyz removes entry");

        // Capacity cap (16) evicts oldest FIFO.
        for id in 1..=20u32 {
            queue_grab_release_commit_into(&mut q, id, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        }
        let all = drain_grab_release_commits_except_in(&mut q, 0);
        assert_eq!(all.len(), 16);
        assert_eq!(all.first().map(|r| r.entity_id), Some(5));
        assert_eq!(all.last().map(|r| r.entity_id), Some(20));
    }

    #[test]
    fn room_acked_intent_seq_zero_carries_over_to_cell_frames() {
        use super::{resolve_local_acked_intent_seq, ACKED_INTENT_SEQ_UNSET};
        let mine = Some(alchemy_protocol::entity_holder_from_slot(0));
        // Before any Room ack: unset -> None.
        assert_eq!(
            resolve_local_acked_intent_seq(&[], ACKED_INTENT_SEQ_UNSET, mine),
            None
        );
        // After Room ack == 0: Cell frame (&[]) carries over Some(0).
        assert_eq!(resolve_local_acked_intent_seq(&[], 0, mine), Some(0));
        // Without local_holder: always None even if cached.
        assert_eq!(resolve_local_acked_intent_seq(&[5], 5, None), None);
    }

    #[test]
    fn presence_outline_mode_maps_self_and_peer_to_uniform_z() {
        use super::{presence_outline_mode, Uniforms};
        use crate::soft_lease_hint::CoeditPresenceKind;

        assert_eq!(presence_outline_mode(None), 0.0);
        assert_eq!(
            presence_outline_mode(Some(CoeditPresenceKind::SelfEditing)),
            1.0
        );
        assert_eq!(
            presence_outline_mode(Some(CoeditPresenceKind::PeerEditing)),
            2.0
        );

        let u_peer = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_presence_outline(presence_outline_mode(Some(CoeditPresenceKind::PeerEditing)));
        assert_eq!(u_peer.opacity[2], 2.0);
        assert_eq!(u_peer.opacity[0], 1.0);

        let u_nan = Uniforms::with_model(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY, [1.0; 4])
            .with_presence_outline(f32::NAN);
        assert_eq!(u_nan.opacity[2], 0.0);
    }

    #[test]
    fn scene_store_projection_restores_late_join_duplicates_and_omits_trashed() {
        use super::{project_render_defs_from_scene_store, BoxDefs};
        use alchemy_protocol::{edit_field_id, SCENE_FLAG_GRABBABLE};
        use alchemy_shared_sim::{CrdtOp, OpTimestamp, PropValue, RoomSnapshot, SceneStore};

        let mut host_store = SceneStore::new();
        assert!(host_store.seed_node(10, None));
        let ts1 = OpTimestamp::new(1, 0);
        let _ = host_store.apply_sparse(CrdtOp::SetProperty {
            ts: ts1,
            node: 10,
            prop_key: edit_field_id::FLAGS,
            value: PropValue::U32(SCENE_FLAG_GRABBABLE),
        });
        let _ = host_store.apply_sparse(CrdtOp::SetProperty {
            ts: ts1,
            node: 10,
            prop_key: edit_field_id::HALF_EXTENT,
            value: PropValue::F32(0.35),
        });

        let mesh_hex = "ab".repeat(32);
        assert!(host_store.seed_node(11, Some(10)));
        let _ = host_store.apply_sparse(CrdtOp::SetProperty {
            ts: ts1,
            node: 11,
            prop_key: edit_field_id::BLAKE3,
            value: PropValue::Bytes(mesh_hex.as_bytes().to_vec()),
        });

        // Duplicate subtree 10..11 → 100..101 on host.
        let plan = alchemy_shared_sim::duplicate_subtree_in_store(
            &mut host_store,
            10,
            None,
            {
                let mut next = 100u32;
                move || {
                    let id = next;
                    next += 1;
                    Some(id)
                }
            },
            {
                let mut next = 1u64;
                move || {
                    let id = next;
                    next += 1;
                    Some(id)
                }
            },
            alchemy_shared_sim::ExternalRefPolicy::Keep,
            OpTimestamp::new(2, 0),
        )
        .expect("duplicate subtree");
        assert_eq!(plan.entity_map, vec![(10, 100), (11, 101)]);

        // Late Join receives RoomSnapshot over the wire and projects render defs
        // on top of canonical Manifest defs (which only contain 10 and 11).
        let proto = RoomSnapshot::from_scene_store(&host_store, 0, 5, [0u8; 32]).to_proto();
        let late_store = RoomSnapshot::from_proto(&proto).to_scene_store();

        let mut box_defs = BoxDefs::default();
        box_defs.half_extents.insert(10, 0.35);
        box_defs.grabbable.insert(10);
        let mut scene_meshes = vec![(11u32, mesh_hex.clone())];

        let first_mesh =
            project_render_defs_from_scene_store(&late_store, &mut box_defs, &mut scene_meshes);
        assert_eq!(first_mesh, Some(11));
        assert_eq!(box_defs.half_extents.get(&100), Some(&0.35));
        assert!(box_defs.grabbable.contains(&100));
        assert!(scene_meshes.contains(&(101, mesh_hex.clone())));

        // Trashing entity 100 removes it from projected render defs on next sync.
        let mut trashed_store = late_store;
        let trash_ts = OpTimestamp::new(trashed_store.max_lamport().saturating_add(1), 0);
        assert!(trashed_store.move_to_trash_sparse(100, trash_ts).is_ok());
        assert!(trashed_store.is_trashed(100));
        let _ =
            project_render_defs_from_scene_store(&trashed_store, &mut box_defs, &mut scene_meshes);
        assert!(!box_defs.half_extents.contains_key(&100));
        assert!(!box_defs.grabbable.contains(&100));
    }

    #[test]
    fn s23_draw_uniform_staging_handles_256_plus_entities_without_cap() {
        use super::{DrawUniformStaging, Uniforms, INITIAL_DRAW_UNIFORM_CAPACITY};
        use glam::{Mat4, Vec3};

        let mut staging = DrawUniformStaging::new(256, INITIAL_DRAW_UNIFORM_CAPACITY);
        let stride = staging.stride();
        assert_eq!(stride % 256, 0);
        assert!(stride as usize >= std::mem::size_of::<Uniforms>());

        // Floor (1) + Meshes (64) + Boxes (256) + Remotes (16) = 337 slots (> old 16-slot cap).
        let total = 1 + 64 + 256 + 16;
        let mut offsets = Vec::with_capacity(total);
        for i in 0..total {
            let u = Uniforms::with_model(
                Mat4::IDENTITY,
                Mat4::from_translation(Vec3::new(i as f32, 0.0, 0.0)),
                [1.0, 1.0, 1.0, 1.0],
            );
            let off = staging.push(&u).expect("slot within dynamic pool limit");
            assert_eq!(off, (i as u32) * stride);
            offsets.push(off);
        }
        assert_eq!(staging.slot_count(), total);
        assert_eq!(staging.bytes().len(), total * (stride as usize));
        assert_eq!(offsets.len(), total);
    }

    #[test]
    fn s23_draw_uniform_staging_reuses_buffer_zero_realloc_in_steady_state() {
        use super::{DrawUniformStaging, Uniforms, INITIAL_DRAW_UNIFORM_CAPACITY};
        use glam::Mat4;

        let mut staging = DrawUniformStaging::new(256, INITIAL_DRAW_UNIFORM_CAPACITY);
        let u = Uniforms::with_model(Mat4::IDENTITY, Mat4::IDENTITY, [1.0, 1.0, 1.0, 1.0]);

        // Frame 1: grow beyond initial 64 capacity to 256 slots.
        staging.begin_pass();
        for _ in 0..256 {
            assert!(staging.push(&u).is_some());
        }
        let cap_after_warmup = staging.byte_capacity();

        // Steady state: 10 frames of 256 slots must not reallocate.
        for _ in 0..10 {
            staging.begin_pass();
            for _ in 0..256 {
                assert!(staging.push(&u).is_some());
            }
            assert_eq!(staging.byte_capacity(), cap_after_warmup);
        }
    }

    #[test]
    fn s23_draw_uniform_staging_enforces_max_slots_and_custom_alignment() {
        use super::{align_uniform_stride, DrawUniformStaging, Uniforms};
        use glam::Mat4;

        let stride_512 = align_uniform_stride(std::mem::size_of::<Uniforms>(), 512);
        assert_eq!(stride_512 % 512, 0);
        assert!(stride_512 as usize >= std::mem::size_of::<Uniforms>());

        let mut staging = DrawUniformStaging::with_max_slots(512, 2, 3);
        let u = Uniforms::with_model(Mat4::IDENTITY, Mat4::IDENTITY, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(staging.push(&u), Some(0));
        assert_eq!(staging.push(&u), Some(stride_512));
        assert_eq!(staging.push(&u), Some(stride_512 * 2));
        let len_at_cap = staging.bytes().len();
        assert_eq!(staging.push(&u), None);
        assert_eq!(staging.slot_count(), 3);
        assert_eq!(staging.bytes().len(), len_at_cap);
    }
}
