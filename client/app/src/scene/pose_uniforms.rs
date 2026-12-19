//! Scene pose, camera look, GPU uniform layout, AEAD refresh state, and world-view contracts.
//!
//! Guarantees: deterministic `EntityPose` / `CameraLook` / `Uniforms` transforms, draw-safety
//! clamps (`DRAW_SAFE_MAX_ABS_*`), and pure RoomKey AEAD grace/commit transitions.
//! Non-guarantees: wgpu device/pipeline ownership (see `gpu` / `mesh_gpu`) or Zenoh session I/O.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Procedural geometry selected for an entity's draw entry in [`BoxDefs`] (s-772 / s-812).
///
/// Absent entry in [`BoxDefs::draw_shapes`] defaults to the legacy unit cube at
/// [`BoxDefs::half_extents`], keeping Manifest / primitive / legacy paths unchanged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProceduralDrawShape {
    /// Axis-aligned box scaled by `half_extents * 2.0`.
    Box { half_extents: [f32; 3] },
    /// UV sphere scaled uniformly by `radius * 2.0` (`segments` = canonical longitude count).
    Sphere { radius: f32, segments: u32 },
    /// XZ plane quad scaled by `(width, 1.0, depth)` (`QuadMesh` · s-812).
    Quad { width: f32, depth: f32 },
}

/// Manifest cuboid / procedural draw defs shared by draw / Grab (Arc swap on Manifest apply).
#[derive(Clone, Default)]
pub struct BoxDefs {
    pub grabbable: HashSet<u32>,
    /// Procedural **draw** half-extents: MeshRenderer projection, or node
    /// `HALF_EXTENT` when Material／MeshRenderer are not enabled (Manifest /
    /// primitive, and intermediate kinds like BoxMesh-only). Material-only
    /// draw from `HALF_EXTENT` was removed in s-737.
    pub half_extents: HashMap<u32, f32>,
    /// Optional explicit procedural draw geometry resolved from `MeshRenderer` → [`alchemy_shared_sim::MeshAssetView`] (s-772).
    pub draw_shapes: HashMap<u32, ProceduralDrawShape>,
    /// Grab / client-hit half-extents when the move target lacks draw projection
    /// (s-735 ObjectRoot; Size from subtree Collider). Prefer over
    /// [`Self::half_extents`] for pick; does **not** feed GPU box draws.
    pub grab_half_extents: HashMap<u32, f32>,
    /// Resolved `StaticMesh` component draw definitions (`entity_id` → canonical lowercase 64-hex
    /// `blake3` shared via `Arc<str>` to avoid per-frame clones in `refresh_draw_pose_cache`) (s-814).
    ///
    /// Drawn with the entity's exact Transform and `Material` (without legacy coin tilt / auto-scale),
    /// kept separate from legacy `SceneEntry.blake3` (`scene_meshes`) and procedural `draw_shapes`.
    pub static_meshes: HashMap<u32, Arc<str>>,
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

    /// Resolve procedural draw geometry for `id` (`draw_shapes` override → uniform cube from `half_extents`).
    #[inline]
    pub fn draw_shape(&self, id: u32) -> Option<ProceduralDrawShape> {
        if let Some(&shape) = self.draw_shapes.get(&id) {
            return Some(shape);
        }
        self.half_extents
            .get(&id)
            .map(|&he| ProceduralDrawShape::Box {
                half_extents: [he, he, he],
            })
    }
}

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

use alchemy_protocol::scene_entry_is_user_root;

use crate::mesh::CpuMesh;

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
pub(super) const DRAW_SAFE_MAX_ABS_POS: f32 = 1.0e4;
pub(super) const DRAW_SAFE_MAX_ABS_SCALE: f32 = 1.0e3;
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
pub(super) fn inherit_grab_prediction_under_parent(
    child_wire: EntityPose,
    parent_wire: EntityPose,
    parent_pred: crate::sync::owned_prediction::PredictionPose,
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

/// Reject non-finite, non-positive, or runaway `scale_mul` (Manifest half_extent, procedural shape, …).
pub(super) fn scale_mul_draw_safe(scale_mul: Vec3) -> bool {
    scale_mul.is_finite()
        && scale_mul.x > 0.0
        && scale_mul.y > 0.0
        && scale_mul.z > 0.0
        && scale_mul.x <= DRAW_SAFE_MAX_ABS_SCALE
        && scale_mul.y <= DRAW_SAFE_MAX_ABS_SCALE
        && scale_mul.z <= DRAW_SAFE_MAX_ABS_SCALE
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
pub(super) struct MeshVertex {
    pub(super) position: [f32; 3],
    pub(super) normal: [f32; 3],
    pub(super) tangent: [f32; 4],
    pub(super) uv0: [f32; 2],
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
pub(super) fn srgb_to_linear_channel(c: f32) -> f32 {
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
pub(super) fn srgb_rgba_to_linear(rgba: [f32; 4]) -> [f32; 4] {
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

    pub(super) fn identity_rot() -> [f32; 4] {
        [0.0, 0.0, 0.0, 1.0]
    }

    /// Floor / CPU-TRS fallback: full model in `model_override`. `color` is sRGB RGBA.
    pub(super) fn with_model(view_proj: Mat4, model: Mat4, color: [f32; 4]) -> Self {
        Self {
            view_proj: view_proj.to_cols_array_2d(),
            color: srgb_rgba_to_linear(color),
            scale_mul: [1.0, 1.0, 1.0],
            pack_index: crate::sync::epoch_view::PACK_INDEX_MODEL_OVERRIDE,
            extra_rot: Self::identity_rot(),
            model_override: model.to_cols_array_2d(),
            opacity: Self::OPAQUE,
            camera_pos: [0.0; 4],
        }
    }

    /// Set world-space camera position for PBS specular evaluation (non-finite → origin).
    pub(super) fn with_camera_pos(mut self, pos: Vec3) -> Self {
        let p = if pos.is_finite() { pos } else { Vec3::ZERO };
        self.camera_pos = [p.x, p.y, p.z, 0.0];
        self
    }

    /// Same uniforms drawn with `opacity` (clamped; non-finite → `0.0`, i.e. not drawn).
    pub(super) fn with_opacity(mut self, opacity: f32) -> Self {
        let o = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.opacity[0] = o;
        self
    }

    /// Set whether `fs_main` must apply Linear→sRGB encoding (true for non-sRGB targets).
    pub(super) fn with_encode_srgb(mut self, encode_srgb: bool) -> Self {
        self.opacity[1] = if encode_srgb { 1.0 } else { 0.0 };
        self
    }

    /// Set co-editing SoftLease presence outline mode (S10: `0.0` none, `1.0` self, `2.0` peer).
    pub(super) fn with_presence_outline(mut self, mode: f32) -> Self {
        self.opacity[2] = if mode.is_finite() { mode } else { 0.0 };
        self
    }

    /// Epoch `out[pack_index]` TRS × `scale_mul` × `extra_rot`.
    pub(super) fn with_epoch(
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

/// Job sent to the `mesh-remount` background worker (`room.rs`) (x007d / #354 / s-814).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MeshRemountJob {
    /// Legacy `SceneEntry.blake3` (64-hex; fetched from connected `assets_url`).
    LegacyBlake3(String),
    /// `StaticMesh` component `alch://` Asset URI (authority-checked before any HTTP GET).
    StaticMeshUri { blake3: String, uri: String },
    /// Room has neither legacy `SceneEntry.blake3` nor resolved `StaticMesh` URIs.
    ClearMeshes(String),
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
