//! Display-frame freeze, pose/scale resolution, FPS eye cache, and Grab pick/highlight queries.
//!
//! Guarantees: one frozen α / PrevCurr / eye snapshot per client frame (`begin_display_frame`),
//! coherent prediction precedence (`owned_prediction -> scale_override -> pending_local -> epoch`),
//! and consistent descendant-to-ObjectRoot Grab pick/highlight mapping.
//! Non-guarantees: authority reconciliation (`grab_prediction`) or GPU draw submission (`gpu`).

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::reconcile::{
    default_eye_pose, entity_pose_from_gpu_row, eye_cache_hit, resolve_user_root_display_pose,
};
use crate::scene::pose_uniforms::{
    inherit_grab_prediction_under_parent, BoxDefs, EntityPose, LOCAL_USER_ROOT_UNSET,
};

use super::state::SharedState;

impl SharedState {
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
        self.display_pose_for_draw_with_display(entity_id, wire, None)
    }

    fn display_pose_for_draw_with_display(
        &self,
        entity_id: u32,
        wire: EntityPose,
        display: Option<&crate::sync::epoch_view::DisplayFrame>,
    ) -> (EntityPose, bool) {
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
            if alchemy_shared_sim::entity_enclosing_body_or_object_root(store.as_ref(), entity_id)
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
        let pose = if let Some(frame) = display {
            frame
                .pose_for_entity(entity_id)
                .map(|out| entity_pose_from_gpu_row(out, wire))
                .unwrap_or(wire)
        } else {
            self.epoch
                .with_display_frame(std::time::Instant::now(), |frame| {
                    frame
                        .pose_for_entity(entity_id)
                        .map(|out| entity_pose_from_gpu_row(out, wire))
                        .unwrap_or(wire)
                })
                .unwrap_or(wire)
        };
        (pose, false)
    }

    /// Scale for draw: held/released prediction, else in-flight `pending_edits` SCALE_* (s-696).
    pub(super) fn draw_scale_override(
        &self,
        entity_id: u32,
        wire: [f32; 3],
    ) -> Option<(f32, f32, f32)> {
        if let Ok(owned) = self.owned_prediction.lock() {
            if let Some(s) = owned.held_scale_for(entity_id) {
                return Some((s[0], s[1], s[2]));
            }
            // s-736 / s-788: Body/ObjectRoot scale preview (held or released sticky) covers MeshRenderer descendants.
            if let Some((root, s)) = owned.object_root_scale_inherit_source(entity_id) {
                drop(owned);
                let store = self.scene_store.load();
                if alchemy_shared_sim::entity_enclosing_body_or_object_root(
                    store.as_ref(),
                    entity_id,
                ) == Some(root)
                {
                    return Some((s[0], s[1], s[2]));
                }
            }
        }
        use alchemy_protocol::edit_field_id::{SCALE_X, SCALE_Y, SCALE_Z};
        use alchemy_shared_sim::PropValue;
        let root = {
            let store = self.scene_store.load();
            alchemy_shared_sim::entity_enclosing_body_or_object_root(store.as_ref(), entity_id)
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

    /// Wire Curr for a specific `user_root` id (unset → default eye). Not for draw/Grab/view.
    pub(super) fn user_root_wire_pose_for(&self, id: u32) -> EntityPose {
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
    /// [`crate::scene::DesktopPov`] (s-700); Live/cinematic cameras are out of scope.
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

    pub(super) fn compute_user_root_pose_for(&self, id: u32) -> EntityPose {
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
        let clamped = uniform.clamp(
            alchemy_client_core::gizmo::GIZMO_SCALE_MIN,
            alchemy_client_core::gizmo::GIZMO_SCALE_MAX,
        );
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
            .clamp(
                alchemy_client_core::gizmo::GIZMO_SCALE_MIN,
                alchemy_client_core::gizmo::GIZMO_SCALE_MAX,
            )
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

        // One hit pose per grab id (lowest draw eid wins for stable pick center; else body/ObjectRoot).
        let boxes = collect_grabbable_display_poses(store.as_ref(), &defs, &wires, |eid, wire| {
            self.display_pose_for(eid, wire)
        });
        (boxes, defs)
    }

    /// Display pose of the Grab **move target** (ObjectRoot / Grabbable 載体) for prediction.
    pub fn grab_move_display_pose(&self, grab_eid: u32) -> Option<EntityPose> {
        let wire = self.world.lock().ok()?.entities.get(&grab_eid).copied()?;
        Some(self.display_pose_for(grab_eid, wire))
    }

    /// Resolve a `Canvas` entity's current display pose including live local Grab prediction,
    /// parent `ObjectRoot` prediction inheritance, scale overrides, and frozen `DisplayFrame`
    /// fallback (s-885). Returns `None` fail-closed when neither `world` nor `display` has a pose.
    pub fn canvas_display_pose(
        &self,
        entity_id: u32,
        display: Option<&crate::sync::epoch_view::DisplayFrame>,
    ) -> Option<EntityPose> {
        let wire = self
            .world
            .lock()
            .ok()
            .and_then(|w| w.entities.get(&entity_id).copied())
            .or_else(|| {
                display
                    .and_then(|d| d.pose_for_entity(entity_id))
                    .map(|row| entity_pose_from_gpu_row(row, EntityPose::default()))
            })?;
        Some(
            self.display_pose_for_draw_with_display(entity_id, wire, display)
                .0,
        )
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
    /// ObjectRoot / RigidBody grab targets often have no draw half-extent; brighten MeshRenderer descendants.
    pub fn grab_highlight_matches_drawn(&self, highlight_eid: u32, drawn_eid: u32) -> bool {
        let store = self.scene_store.load();
        grab_highlight_matches_drawn_in_store(store.as_ref(), highlight_eid, drawn_eid)
    }
}

/// Pure helper backing [`SharedState::grabbable_display_poses`] (s-736 / s-788).
///
/// Maps drawn descendants to their enclosing body/ObjectRoot grab target (`RigidBody` preferred
/// over `ObjectRoot` fallback), then adds remaining grabbable roots without drawn geometry.
pub(in crate::scene) fn collect_grabbable_display_poses<F>(
    store: &alchemy_shared_sim::SceneStore,
    defs: &BoxDefs,
    wires: &HashMap<u32, EntityPose>,
    mut resolve_pose: F,
) -> Vec<(u32, EntityPose)>
where
    F: FnMut(u32, EntityPose) -> EntityPose,
{
    let mut hit_by_grab: HashMap<u32, EntityPose> = HashMap::new();
    let mut draw_ids: Vec<u32> = defs
        .half_extents
        .keys()
        .chain(defs.static_meshes.keys())
        .copied()
        .collect();
    draw_ids.sort_unstable();
    draw_ids.dedup();

    for draw_eid in draw_ids {
        let Some(&wire) = wires.get(&draw_eid) else {
            continue;
        };
        let grab_eid = alchemy_shared_sim::entity_enclosing_body_or_object_root(store, draw_eid)
            .filter(|root| defs.grabbable.contains(root))
            .or_else(|| defs.grabbable.contains(&draw_eid).then_some(draw_eid));
        let Some(grab_eid) = grab_eid else {
            continue;
        };
        hit_by_grab
            .entry(grab_eid)
            .or_insert_with(|| resolve_pose(draw_eid, wire));
    }

    for &grab_eid in &defs.grabbable {
        if hit_by_grab.contains_key(&grab_eid) {
            continue;
        }
        let Some(&wire) = wires.get(&grab_eid) else {
            continue;
        };
        hit_by_grab.insert(grab_eid, resolve_pose(grab_eid, wire));
    }

    let mut boxes: Vec<(u32, EntityPose)> = hit_by_grab.into_iter().collect();
    boxes.sort_unstable_by_key(|(grab_eid, _)| *grab_eid);
    boxes
}

/// Pure helper backing [`SharedState::grab_highlight_matches_drawn`] (s-736 / s-788).
pub(in crate::scene) fn grab_highlight_matches_drawn_in_store(
    store: &alchemy_shared_sim::SceneStore,
    highlight_eid: u32,
    drawn_eid: u32,
) -> bool {
    if highlight_eid == drawn_eid {
        return true;
    }
    alchemy_shared_sim::entity_enclosing_body_or_object_root(store, drawn_eid)
        == Some(highlight_eid)
}
