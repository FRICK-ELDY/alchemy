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
//! when mirrored); healing the underlying sticky pose (skip only); Live/cinematic camera modes;
//! XR POV redefinition (Desktop F5 third-person is s-700);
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
    /// Procedural **draw** half-extents: MeshRenderer projection, or node
    /// `HALF_EXTENT` when Material／MeshRenderer are not enabled (Manifest /
    /// primitive, and intermediate kinds like BoxMesh-only). Material-only
    /// draw from `HALF_EXTENT` was removed in s-737.
    pub half_extents: HashMap<u32, f32>,
    /// Grab / client-hit half-extents when the move target lacks draw projection
    /// (s-735 ObjectRoot; Size from subtree BoxCollider). Prefer over
    /// [`Self::half_extents`] for pick; does **not** feed GPU box draws.
    pub grab_half_extents: HashMap<u32, f32>,
}

impl BoxDefs {
    /// Half-extent used for Desktop/XR Grab pick (grab map → draw map → default).
    #[inline]
    pub fn grab_half_extent(&self, id: u32) -> f32 {
        self.grab_half_extents
            .get(&id)
            .or_else(|| self.half_extents.get(&id))
            .copied()
            .unwrap_or(BOX_HALF_EXTENT)
    }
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
/// Default standing eye height above virtual feet (meters).
///
/// Desktop self-scale (s-699) pivots about feet: `display_eye.y = root.y + DEFAULT_EYE_Y * (s - 1)`.
pub const DEFAULT_EYE_Y: f32 = 1.6;

/// Desktop FPS eye under client-local user scale (s-699 feet-pivot).
///
/// `root` is the unscaled standing eye (`user_root`). Virtual feet sit `DEFAULT_EYE_Y` below;
/// scale `s` raises/lowers the display eye about those feet. Non-finite / non-positive `s` → 1.
/// Guarantees: Y-only elevation; other TRS fields copied. Non-guarantees: XR floor compression.
#[inline]
pub fn desktop_display_eye(root: EntityPose, user_scale: f32) -> EntityPose {
    let s = if user_scale.is_finite() && user_scale > 0.0 {
        user_scale
    } else {
        1.0
    };
    let mut eye = root;
    eye.y = root.y + DEFAULT_EYE_Y * (s - 1.0);
    eye
}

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

/// Re-express `child_wire` under a Grab-predicted parent (ObjectRoot / Grabbable 載体).
///
/// Preserves the child↔parent relative TRS from wire, then applies the parent's predicted
/// world pose — so MeshRenderer on `view/render` follows ObjectRoot prediction (s-736).
fn inherit_grab_prediction_under_parent(
    child_wire: EntityPose,
    parent_wire: EntityPose,
    parent_pred: crate::owned_prediction::PredictionPose,
) -> EntityPose {
    let parent_q = parent_wire.rotation();
    let parent_s = parent_wire.scale();
    let child_q = child_wire.rotation();
    let child_p = child_wire.position();
    let parent_p = parent_wire.position();

    let inv_s = Vec3::new(
        if parent_s.x.abs() > 1e-6 {
            1.0 / parent_s.x
        } else {
            0.0
        },
        if parent_s.y.abs() > 1e-6 {
            1.0 / parent_s.y
        } else {
            0.0
        },
        if parent_s.z.abs() > 1e-6 {
            1.0 / parent_s.z
        } else {
            0.0
        },
    );
    let rel = parent_q.inverse() * (child_p - parent_p) * inv_s;
    let rel_q = (parent_q.inverse() * child_q).normalize();

    let pred_q = {
        let q = glam::Quat::from_xyzw(
            parent_pred.qx,
            parent_pred.qy,
            parent_pred.qz,
            parent_pred.qw,
        );
        if q.length_squared() < 1e-12 {
            glam::Quat::IDENTITY
        } else {
            q.normalize()
        }
    };
    let pred_p = Vec3::new(parent_pred.x, parent_pred.y, parent_pred.z);
    // Parent predicted scale is not tracked separately here; keep wire parent scale for relative.
    let world_p = pred_p + pred_q * (rel * parent_s);
    let world_q = (pred_q * rel_q).normalize();
    EntityPose {
        x: world_p.x,
        y: world_p.y,
        z: world_p.z,
        qx: world_q.x,
        qy: world_q.y,
        qz: world_q.z,
        qw: world_q.w,
        sx: child_wire.sx,
        sy: child_wire.sy,
        sz: child_wire.sz,
        r: child_wire.r,
        g: child_wire.g,
        b: child_wire.b,
        a: child_wire.a,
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

/// Desktop render POV (s-700). Grab / WASD Intent stay on the feet-pivoted display eye;
/// only the view matrix camera moves in [`DesktopPov::ThirdPerson`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DesktopPov {
    #[default]
    FirstPerson,
    ThirdPerson,
}

/// Third-person camera: meters behind the eye along horizontal look yaw (s-700).
pub const DESKTOP_THIRD_PERSON_BACK: f32 = 2.5;
/// Third-person camera: meters above the eye (s-700).
pub const DESKTOP_THIRD_PERSON_UP: f32 = 0.75;

/// World-space Desktop camera origin for [`DesktopPov`] (s-700).
///
/// `anchor` is the first-person display eye. ThirdPerson backs along horizontal yaw and
/// raises by [`DESKTOP_THIRD_PERSON_UP`]. Non-guarantees: collision pull-in; VR HMD POV.
#[inline]
pub fn desktop_camera_position(anchor: Vec3, look: CameraLook, pov: DesktopPov) -> Vec3 {
    match pov {
        DesktopPov::FirstPerson => anchor,
        DesktopPov::ThirdPerson => {
            let yaw = look.yaw;
            let forward_h = Vec3::new(yaw.sin(), 0.0, -yaw.cos());
            anchor - forward_h * DESKTOP_THIRD_PERSON_BACK + Vec3::Y * DESKTOP_THIRD_PERSON_UP
        }
    }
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
    /// Highest verified `RenderFrame.scene_rev` observed on Frame/snapshot apply (P1-1).
    /// Used so Interest-enter catchup is skipped when the edit watermark is already caught up.
    pub last_observed_host_scene_rev: AtomicU64,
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
    /// Context Scale mode: empty-hand XR two-hand → UserRoot self scale (s-698 · Resonite-style).
    pub scale_mode: AtomicBool,
    /// Client-local UserRoot uniform scale multiplier (default 1.0 · s-698). Display / eye only.
    pub user_scale_uniform: Mutex<f32>,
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
    /// CreateNode op_id → next s-736 +B hierarchy step after Commit (`box`…`render` chain).
    pub pending_procedural_box_macro_ops:
        Mutex<HashMap<u64, crate::spatial_lens::inspector_edit::ProceduralBoxMacroAwait>>,
    /// CreateNode op_ids that should Reparent `child` under the new entity after Commit (s-717).
    /// Value = child entity id to move; Reparent failure → orphan Despawn cleanup.
    pub pending_parent_create_ops: Mutex<HashMap<u64, u32>>,
    /// Reparent op_id → (new_parent, child, already_retried) for parent-create follow-up (s-717).
    /// SoftLease/RATE は `already_retried=false` のときだけ 1 回リトライ。それ以外の reject → Despawn。
    pub pending_parent_reparent_ops: Mutex<HashMap<u64, (u32, u32, bool)>>,
    /// Hierarchy selection request after parent-create Reparent accepts (new Empty parent · s-717).
    pub pending_hierarchy_select: Mutex<Option<u32>>,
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
    /// Priority: owned Grab prediction (x00ab) → Scale override (held/released / pending_edits
    /// SCALE_* · s-696) → PendingLocalOps (x00e6) → Epoch display.
    ///
    /// s-736: when Grab holds an ObjectRoot (Grabbable 載体), MeshRenderer descendants inherit
    /// that prediction so the drawn Slot follows the move target (host topo follows on Frame;
    /// local prediction must not leave `view/render` behind).
    pub fn display_pose_for_draw(&self, entity_id: u32, wire: EntityPose) -> (EntityPose, bool) {
        let scale_override = self.draw_scale_override(entity_id, [wire.sx, wire.sy, wire.sz]);
        // Snapshot prediction without holding the lock across `world` / `scene_store`.
        let (direct_pred, inherit_held) = if let Ok(owned) = self.owned_prediction.lock() {
            let direct = owned.display_override(entity_id);
            let inherit = match (direct, owned.held_entity, owned.held_pose) {
                (None, Some(held), Some(pose)) if held != entity_id => Some((held, pose)),
                _ => None,
            };
            (direct, inherit)
        } else {
            (None, None)
        };
        if let Some(p) = direct_pred {
            let (sx, sy, sz) = scale_override.unwrap_or((wire.sx, wire.sy, wire.sz));
            return (
                EntityPose {
                    x: p.x,
                    y: p.y,
                    z: p.z,
                    qx: p.qx,
                    qy: p.qy,
                    qz: p.qz,
                    qw: p.qw,
                    sx,
                    sy,
                    sz,
                    r: wire.r,
                    g: wire.g,
                    b: wire.b,
                    a: wire.a,
                },
                true,
            );
        }
        if let Some((held_id, parent_pred)) = inherit_held {
            let store = self.scene_store.load();
            if alchemy_shared_sim::entity_enclosing_object_root(store.as_ref(), entity_id)
                == Some(held_id)
            {
                let (sx, sy, sz) = scale_override.unwrap_or((wire.sx, wire.sy, wire.sz));
                if let Some(parent_wire) = self
                    .world
                    .lock()
                    .ok()
                    .and_then(|w| w.entities.get(&held_id).copied())
                {
                    let mut inherited =
                        inherit_grab_prediction_under_parent(wire, parent_wire, parent_pred);
                    inherited.sx = sx;
                    inherited.sy = sy;
                    inherited.sz = sz;
                    return (inherited, true);
                }
                // ObjectRoot not in Frame yet: +B co-located seed — drive child with pred pose.
                return (
                    EntityPose {
                        x: parent_pred.x,
                        y: parent_pred.y,
                        z: parent_pred.z,
                        qx: parent_pred.qx,
                        qy: parent_pred.qy,
                        qz: parent_pred.qz,
                        qw: parent_pred.qw,
                        sx,
                        sy,
                        sz,
                        r: wire.r,
                        g: wire.g,
                        b: wire.b,
                        a: wire.a,
                    },
                    true,
                );
            }
        }
        if let Some((sx, sy, sz)) = scale_override {
            // Post-Grab Scale Commit preview (released_scale / pending_edits · s-696).
            return (EntityPose { sx, sy, sz, ..wire }, true);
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

    /// Scale for draw: held/released prediction, else in-flight `pending_edits` SCALE_* (s-696).
    fn draw_scale_override(&self, entity_id: u32, wire: [f32; 3]) -> Option<(f32, f32, f32)> {
        if let Ok(owned) = self.owned_prediction.lock() {
            if let Some(s) = owned.held_scale_for(entity_id) {
                return Some((s[0], s[1], s[2]));
            }
            // s-736: ObjectRoot scale preview (held or released sticky) covers MeshRenderer descendants.
            if let Some((root, s)) = owned.object_root_scale_inherit_source(entity_id) {
                drop(owned);
                let store = self.scene_store.load();
                if alchemy_shared_sim::entity_enclosing_object_root(store.as_ref(), entity_id)
                    == Some(root)
                {
                    return Some((s[0], s[1], s[2]));
                }
            }
        }
        use alchemy_protocol::edit_field_id::{SCALE_X, SCALE_Y, SCALE_Z};
        use alchemy_shared_sim::PropValue;
        let root = {
            let store = self.scene_store.load();
            alchemy_shared_sim::entity_enclosing_object_root(store.as_ref(), entity_id)
                .filter(|&r| r != entity_id)
        };
        let Ok(pending) = self.pending_edits.lock() else {
            return None;
        };
        // Prefer this eid's pending SCALE_*; else ObjectRoot (s-736 MeshRenderer descendants).
        for eid in [Some(entity_id), root].into_iter().flatten() {
            let px = pending.node_field(eid, SCALE_X);
            let py = pending.node_field(eid, SCALE_Y);
            let pz = pending.node_field(eid, SCALE_Z);
            if px.is_none() && py.is_none() && pz.is_none() {
                continue;
            }
            return Some((
                match px {
                    Some(PropValue::F32(v)) => *v,
                    _ => wire[0],
                },
                match py {
                    Some(PropValue::F32(v)) => *v,
                    _ => wire[1],
                },
                match pz {
                    Some(PropValue::F32(v)) => *v,
                    _ => wire[2],
                },
            ));
        }
        None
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
            owned.clear_released_scale();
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
    /// Viewpoint anchor remains `local_user_root` (FPS eye). Desktop render POV is local
    /// [`DesktopPov`] (s-700); Live/cinematic cameras are out of scope.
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
        // s-698 / s-699: `user_scale_uniform` → XR floor_model / Desktop
        // `desktop_display_eye` / locomotion only (not baked into sx — avoids
        // double-apply with XR floor scale).
        let wire = self.user_root_wire_pose_for(id);
        self.epoch
            .with_display_frame(std::time::Instant::now(), |frame| {
                resolve_user_root_display_pose(id, wire, Some(frame))
            })
            .unwrap_or_else(|| resolve_user_root_display_pose(id, wire, None))
    }

    /// Read Context Scale mode (s-698).
    #[inline]
    pub fn scale_mode(&self) -> bool {
        self.scale_mode.load(Ordering::Relaxed)
    }

    /// Toggle Context Scale mode; returns the new value (s-698).
    pub fn toggle_scale_mode(&self) -> bool {
        // `fetch_xor(true)` flips; return value is the previous bit → invert for "new".
        !self.scale_mode.fetch_xor(true, Ordering::Relaxed)
    }

    /// Set client-local UserRoot uniform scale (s-698). View/floor/loco read this directly.
    pub fn set_user_scale_uniform(&self, uniform: f32) {
        if !uniform.is_finite() || uniform <= 0.0 {
            return;
        }
        let clamped = uniform.clamp(crate::gizmo::GIZMO_SCALE_MIN, crate::gizmo::GIZMO_SCALE_MAX);
        if let Ok(mut slot) = self.user_scale_uniform.lock() {
            *slot = clamped;
        }
    }

    /// Current client-local UserRoot uniform scale (s-698).
    pub fn user_scale_uniform(&self) -> f32 {
        self.user_scale_uniform
            .lock()
            .map(|g| *g)
            .unwrap_or(1.0)
            .clamp(crate::gizmo::GIZMO_SCALE_MIN, crate::gizmo::GIZMO_SCALE_MAX)
    }

    /// Grabbable pick targets: `(grab_entity_id, hit_pose)`.
    ///
    /// s-736: MeshRenderer draw often lives on a descendant (`view/render`) while Grab moves
    /// the enclosing `ObjectRoot`. Hit AABBs prefer a drawn descendant pose (aim at what you
    /// see); the returned id is always the grabbable move target. Callers must initialize
    /// prediction / attach from [`Self::grab_move_display_pose`], not from `hit_pose`, when
    /// those can diverge (relative Slot offset).
    pub fn grabbable_display_poses(&self) -> (Vec<(u32, EntityPose)>, Arc<BoxDefs>) {
        let defs = self.box_defs_snapshot();
        let store = self.scene_store.load();
        // Snapshot wires then drop `world` before `display_pose_for` (may take `owned_prediction`).
        let wires: std::collections::HashMap<u32, EntityPose> = self
            .world
            .lock()
            .ok()
            .map(|w| w.entities.iter().map(|(&id, &wire)| (id, wire)).collect())
            .unwrap_or_default();

        // One hit pose per grab id (lowest draw eid wins for stable pick center; else ObjectRoot).
        let mut hit_by_grab: std::collections::HashMap<u32, EntityPose> =
            std::collections::HashMap::new();
        let mut draw_ids: Vec<u32> = defs.half_extents.keys().copied().collect();
        draw_ids.sort_unstable();

        for draw_eid in draw_ids {
            let Some(&wire) = wires.get(&draw_eid) else {
                continue;
            };
            let grab_eid =
                alchemy_shared_sim::entity_enclosing_object_root(store.as_ref(), draw_eid)
                    .filter(|root| defs.grabbable.contains(root))
                    .or_else(|| defs.grabbable.contains(&draw_eid).then_some(draw_eid));
            let Some(grab_eid) = grab_eid else {
                continue;
            };
            hit_by_grab
                .entry(grab_eid)
                .or_insert_with(|| self.display_pose_for(draw_eid, wire));
        }

        for &grab_eid in &defs.grabbable {
            if hit_by_grab.contains_key(&grab_eid) {
                continue;
            }
            let Some(&wire) = wires.get(&grab_eid) else {
                continue;
            };
            hit_by_grab.insert(grab_eid, self.display_pose_for(grab_eid, wire));
        }

        let mut boxes: Vec<(u32, EntityPose)> = hit_by_grab.into_iter().collect();
        boxes.sort_unstable_by_key(|(grab_eid, _)| *grab_eid);
        (boxes, defs)
    }

    /// Display pose of the Grab **move target** (ObjectRoot / Grabbable 載体) for prediction.
    pub fn grab_move_display_pose(&self, grab_eid: u32) -> Option<EntityPose> {
        let wire = self.world.lock().ok()?.entities.get(&grab_eid).copied()?;
        Some(self.display_pose_for(grab_eid, wire))
    }

    /// Resolve Grab begin pose: Frame move-target first; if absent (Empty wire gap), seed from
    /// pick `hit_pose` for the same grab id (+B co-located; relative-offset hierarchies may
    /// pop when Frame arrives — host Empty publish fix is the durable path).
    pub fn grab_begin_display_pose(
        &self,
        grab_eid: u32,
        hit_boxes: &[(u32, EntityPose)],
    ) -> Option<EntityPose> {
        if let Some(p) = self.grab_move_display_pose(grab_eid) {
            return Some(p);
        }
        let hit = hit_boxes
            .iter()
            .find(|(id, _)| *id == grab_eid)
            .map(|(_, p)| *p)?;
        log::warn!(
            "grab begin: entity={grab_eid} missing Frame pose; using drawn hit pose as move-target seed"
        );
        Some(hit)
    }

    /// True when `drawn_eid` should receive Desktop Grab aim highlight for `highlight_eid` (s-736).
    ///
    /// ObjectRoot grab targets often have no draw half-extent; brighten MeshRenderer descendants.
    pub fn grab_highlight_matches_drawn(&self, highlight_eid: u32, drawn_eid: u32) -> bool {
        if highlight_eid == drawn_eid {
            return true;
        }
        let store = self.scene_store.load();
        alchemy_shared_sim::entity_enclosing_object_root(store.as_ref(), drawn_eid)
            == Some(highlight_eid)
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
                grab_half_extents: HashMap::new(),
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
            grab_half_extents: HashMap::new(),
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
        if let Ok(mut ops) = self.pending_procedural_box_macro_ops.lock() {
            ops.clear();
        }
        if let Ok(mut ops) = self.pending_parent_create_ops.lock() {
            ops.clear();
        }
        if let Ok(mut ops) = self.pending_parent_reparent_ops.lock() {
            ops.clear();
        }
        if let Ok(mut sel) = self.pending_hierarchy_select.lock() {
            *sel = None;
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
                if let Some(&he) = next.grab_half_extents.get(&old_id) {
                    next.grab_half_extents.insert(new_id, he);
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
        self.scale_mode.store(false, Ordering::Relaxed);
        if let Ok(mut u) = self.user_scale_uniform.lock() {
            *u = 1.0;
        }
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
        self.last_observed_host_scene_rev
            .store(0, Ordering::Relaxed);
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
        self.last_observed_host_scene_rev
            .store(0, Ordering::Relaxed);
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

/// Merge sparse SceneStore shape/mesh/grab definitions into box_defs and scene_meshes
/// (S12 / s-715 / s-735 / s-737).
///
/// Priority: valid 64-hex `BLAKE3` mesh wins over procedural box. Procedural draw uses
/// MeshRenderer + resolved BoxMesh/Material. Material-only `HALF_EXTENT` draw is
/// **removed** ([`alchemy_shared_sim::MATERIAL_ONLY_DRAW_FALLBACK_RETENTION`] = `"removed"`).
/// Manifest / primitive nodes without enabled Material or MeshRenderer may still
/// project node `HALF_EXTENT` (draw gate is narrower than Grab FLAGS gate; s-737
/// only removes Material-only draw).
/// Grab: ObjectRoot-subtree (or Phase1 same-entity) Grabbable + BoxCollider; hit Size from
/// BoxCollider via [`alchemy_shared_sim::entity_grab_hit_half_extent`] (kept out of draw map
/// so ObjectRoot is not double-drawn). Legacy `SCENE_FLAG_GRABBABLE` is suppressed when any
/// of Material / MeshRenderer / BoxMesh / BoxCollider / ObjectRoot / Grabbable is enabled
/// (component authoring path; FLAGS are not Grab SSoT there).
/// When `store` is non-empty, trashed / missing entities are removed from both projections.
/// Returns the first live mesh entity id if any.
pub(crate) fn project_render_defs_from_scene_store(
    store: &alchemy_shared_sim::SceneStore,
    box_defs: &mut BoxDefs,
    scene_meshes: &mut Vec<(u32, String)>,
) -> Option<u32> {
    if !store.is_empty() {
        box_defs.half_extents.retain(|&eid, _| store.is_live(eid));
        box_defs
            .grab_half_extents
            .retain(|&eid, _| store.is_live(eid));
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
            box_defs.grab_half_extents.remove(&eid);
            box_defs.grabbable.remove(&eid);
            scene_meshes.retain(|(id, _)| *id != eid);
            continue;
        }
        if let Some(hex) = store.node_blake3_hex(eid) {
            box_defs.half_extents.remove(&eid);
            box_defs.grab_half_extents.remove(&eid);
            box_defs.grabbable.remove(&eid);
            if let Some((_, existing)) = scene_meshes.iter_mut().find(|(id, _)| *id == eid) {
                *existing = hex;
            } else {
                scene_meshes.push((eid, hex));
            }
            continue;
        }

        if let Some(he) = alchemy_shared_sim::entity_projected_draw_half_extent(store, eid) {
            box_defs.half_extents.insert(eid, he);
        } else {
            box_defs.half_extents.remove(&eid);
        }

        // Canonical grab: ObjectRoot subtree (or Phase1 same-entity) Grabbable + BoxCollider.
        // Legacy FLAGS only when none of the procedural-box authoring kinds below are
        // enabled (wider than the Material/MeshRenderer draw gate; s-737).
        let component_grab = alchemy_shared_sim::entity_component_grabbable(store, eid);
        let on_component_authoring = alchemy_shared_sim::entity_has_enabled_kind(
            store,
            eid,
            alchemy_shared_sim::ComponentKind::MeshRenderer,
        ) || alchemy_shared_sim::entity_has_enabled_kind(
            store,
            eid,
            alchemy_shared_sim::ComponentKind::Material,
        ) || alchemy_shared_sim::entity_has_enabled_kind(
            store,
            eid,
            alchemy_shared_sim::ComponentKind::BoxCollider,
        ) || alchemy_shared_sim::entity_has_enabled_kind(
            store,
            eid,
            alchemy_shared_sim::ComponentKind::BoxMesh,
        ) || alchemy_shared_sim::entity_has_enabled_kind(
            store,
            eid,
            alchemy_shared_sim::ComponentKind::ObjectRoot,
        ) || alchemy_shared_sim::entity_has_enabled_kind(
            store,
            eid,
            alchemy_shared_sim::ComponentKind::Grabbable,
        );
        let legacy_grab = !component_grab
            && !on_component_authoring
            && box_defs.half_extents.contains_key(&eid)
            && alchemy_protocol::scene_entry_grabbable(store.node_flags(eid));
        if component_grab || legacy_grab {
            box_defs.grabbable.insert(eid);
        } else {
            box_defs.grabbable.remove(&eid);
        }
        if let Some(he) = alchemy_shared_sim::entity_grab_hit_half_extent(store, eid) {
            box_defs.grab_half_extents.insert(eid, he);
        } else {
            box_defs.grab_half_extents.remove(&eid);
        }
    }

    scene_meshes.first().map(|(id, _)| *id)
}

mod gpu;
pub use gpu::*;

#[cfg(test)]
mod tests;
