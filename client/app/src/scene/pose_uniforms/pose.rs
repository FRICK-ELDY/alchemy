//! Entity pose, camera look, Desktop POV, locomotion intent, and draw-safety clamps.
//!
//! Guarantees: deterministic `EntityPose` / `CameraLook` transforms, finite draw-safety bounds,
//! and feet-pivoted Desktop eye/camera projection.
//! Non-guarantees: host OOB/sanitize policy, XR POV redefinition, or network transport.

use std::sync::Mutex;

use alchemy_protocol::scene_entry_is_user_root;
use glam::Vec3;

/// Sentinel: Presence has not assigned a local user_root yet.
pub const LOCAL_USER_ROOT_UNSET: u32 = 0;

/// Sentinel for [`crate::scene::SharedState::last_acked_intent_seq`] before any Room frame ack is observed (#565).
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
pub(in crate::scene) const DRAW_SAFE_MAX_ABS_POS: f32 = 1.0e4;
pub(in crate::scene) const DRAW_SAFE_MAX_ABS_SCALE: f32 = 1.0e3;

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
pub(in crate::scene) fn inherit_grab_prediction_under_parent(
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
pub(in crate::scene) fn scale_mul_draw_safe(scale_mul: Vec3) -> bool {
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
