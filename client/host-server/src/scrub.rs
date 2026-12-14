//! Inspector POS volatile scrub ingest → Frame overlay (x012a).
//!
//! Guarantees: `…/scrub` AEAD + session Ed25519 + Session-bound; latest-per-entity
//! overlay into wire poses; TTL expiry; Grab-held POS/ROT discard (SCALE-only may
//! still apply · s-696); never touches SoftLease / CRDT / sparse / `…/edit`.
//! Non-guarantees: trajectory completeness; SoftLease gating; XR scrub.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_protocol::decode_limits::{check_inspector_pos_scrub, check_payload_bytes, WireClass};
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::wire_crypto::{verify_inspector_pos_scrub, PUBLIC_KEY_LENGTH};
use alchemy_protocol::{scrub_dirty, InspectorPosScrub, Message};
use anyhow::{anyhow, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use host_server::room_aead;
use host_server::session::SessionTable;

use crate::network_worker::Pose;
use crate::sim::PhysicsWorld;

/// Drop overlay if no refresh within this window (~6 Intent frames at 30Hz).
pub const SCRUB_OVERLAY_TTL: Duration = Duration::from_millis(200);

/// Scale clamp bounds shared with Inspector Scale scrub (S4 · §9).
const SCRUB_SCALE_MIN: f64 = 0.01;
const SCRUB_SCALE_MAX: f64 = 100.0;

#[derive(Clone, Debug)]
pub struct ScrubOverlay {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub qx: f64,
    pub qy: f64,
    pub qz: f64,
    pub qw: f64,
    pub sx: f64,
    pub sy: f64,
    pub sz: f64,
    pub dirty_mask: u32,
    pub scrub_seq: u64,
    pub session_pub: Vec<u8>,
    pub updated_at: Instant,
}

#[derive(Default)]
pub struct ScrubOverlayTable {
    /// entity_id → latest accepted scrub preview.
    by_entity: HashMap<u32, ScrubOverlay>,
}

pub type SharedScrubOverlays = Arc<Mutex<ScrubOverlayTable>>;

impl ScrubOverlayTable {
    pub fn shared() -> SharedScrubOverlays {
        Arc::new(Mutex::new(Self::default()))
    }

    /// Insert or replace if `scrub_seq` is newer for the same session (or first).
    pub fn note(&mut self, entity_id: u32, overlay: ScrubOverlay) {
        match self.by_entity.get(&entity_id) {
            Some(prev)
                if prev.session_pub == overlay.session_pub
                    && overlay.scrub_seq <= prev.scrub_seq =>
            {
                // Stale / duplicate from same session.
            }
            _ => {
                self.by_entity.insert(entity_id, overlay);
            }
        }
    }

    pub fn clear_entity(&mut self, entity_id: u32) {
        self.by_entity.remove(&entity_id);
    }

    pub fn clear_entities(&mut self, ids: impl IntoIterator<Item = u32>) {
        for id in ids {
            self.clear_entity(id);
        }
    }

    fn expire(&mut self, now: Instant) {
        self.by_entity
            .retain(|_, o| now.saturating_duration_since(o.updated_at) <= SCRUB_OVERLAY_TTL);
    }

    /// Apply live overlays onto wire pose scratch (mutates in place; may append).
    pub fn apply_to_poses(
        &mut self,
        now: Instant,
        world: &PhysicsWorld,
        poses: &mut Vec<(u32, Pose)>,
    ) {
        self.expire(now);
        if self.by_entity.is_empty() {
            return;
        }
        let mut doomed = Vec::new();
        const SCALE_ONLY: u32 = scrub_dirty::SCALE_X | scrub_dirty::SCALE_Y | scrub_dirty::SCALE_Z;
        for (&entity_id, overlay) in &self.by_entity {
            // Grab owns pose (POS/ROT). SCALE-only overlays still apply so peers see
            // Desktop Shift+wheel preview while the holder keeps the object (s-696).
            let grabbed = world.is_grabbed_or_has_grabbed_relative(entity_id);
            if grabbed && (overlay.dirty_mask & !SCALE_ONLY) != 0 {
                doomed.push(entity_id);
                continue;
            }
            if grabbed && (overlay.dirty_mask & SCALE_ONLY) == 0 {
                doomed.push(entity_id);
                continue;
            }
            if let Some((_, pose)) = poses.iter_mut().find(|(id, _)| *id == entity_id) {
                apply_dirty_axes(pose, overlay);
                continue;
            }
            if let Some(mut pose) = pose_from_sim(world, entity_id) {
                apply_dirty_axes(&mut pose, overlay);
                if pose_xyz_finite(&pose) {
                    poses.push((entity_id, pose));
                }
            }
        }
        for id in doomed {
            self.by_entity.remove(&id);
        }
    }
}

fn apply_dirty_axes(pose: &mut Pose, overlay: &ScrubOverlay) {
    if overlay.dirty_mask & scrub_dirty::X != 0 {
        pose.x = overlay.x;
    }
    if overlay.dirty_mask & scrub_dirty::Y != 0 {
        pose.y = overlay.y;
    }
    if overlay.dirty_mask & scrub_dirty::Z != 0 {
        pose.z = overlay.z;
    }
    if overlay.dirty_mask & scrub_dirty::ROT != 0 {
        let len_sq = overlay.qx * overlay.qx
            + overlay.qy * overlay.qy
            + overlay.qz * overlay.qz
            + overlay.qw * overlay.qw;
        if len_sq.is_finite() && len_sq > 1e-12 {
            let inv = len_sq.sqrt().recip();
            pose.qx = overlay.qx * inv;
            pose.qy = overlay.qy * inv;
            pose.qz = overlay.qz * inv;
            pose.qw = overlay.qw * inv;
        }
    }
    if overlay.dirty_mask & scrub_dirty::SCALE_X != 0 {
        pose.sx = overlay.sx.clamp(SCRUB_SCALE_MIN, SCRUB_SCALE_MAX);
    }
    if overlay.dirty_mask & scrub_dirty::SCALE_Y != 0 {
        pose.sy = overlay.sy.clamp(SCRUB_SCALE_MIN, SCRUB_SCALE_MAX);
    }
    if overlay.dirty_mask & scrub_dirty::SCALE_Z != 0 {
        pose.sz = overlay.sz.clamp(SCRUB_SCALE_MIN, SCRUB_SCALE_MAX);
    }
}

fn pose_xyz_finite(pose: &Pose) -> bool {
    pose.x.is_finite() && pose.y.is_finite() && pose.z.is_finite()
}

fn pose_from_sim(world: &PhysicsWorld, entity_id: u32) -> Option<Pose> {
    if let Some((t, q)) = world.mesh_pose_for(entity_id) {
        let scale = world.scale_for(entity_id);
        let rgba = world.color_for(entity_id);
        return Some(pose_trs(t, q, scale, rgba));
    }
    let idx = world
        .boxes
        .entity_ids
        .iter()
        .position(|&id| id == entity_id)?;
    let (t, q) = world.box_pose(idx);
    let scale = world.scale_for(entity_id);
    let rgba = world.color_for(entity_id);
    let mut pose = pose_trs(t, q, scale, rgba);
    // Preserve holder if any slot holds this box.
    for slot in 0..world.user_root_slot_count() {
        if world.grab_entity_id(slot) == Some(entity_id) {
            pose.holder = alchemy_protocol::entity_holder_from_slot(slot as u8);
            break;
        }
    }
    Some(pose)
}

fn pose_trs(
    translation: (f32, f32, f32),
    quat_xyzw: [f32; 4],
    scale: [f32; 3],
    rgba: (f32, f32, f32, f32),
) -> Pose {
    let (x, y, z) = translation;
    let (r, g, b, a) = rgba;
    Pose {
        x: f64::from(x),
        y: f64::from(y),
        z: f64::from(z),
        qx: f64::from(quat_xyzw[0]),
        qy: f64::from(quat_xyzw[1]),
        qz: f64::from(quat_xyzw[2]),
        qw: f64::from(quat_xyzw[3]),
        sx: f64::from(scale[0]),
        sy: f64::from(scale[1]),
        sz: f64::from(scale[2]),
        r,
        g,
        b,
        a,
        holder: alchemy_protocol::ENTITY_HOLDER_NONE,
    }
}

/// Accept a verified scrub into the overlay table (finite + dirty already checked).
pub fn accept_scrub(table: &mut ScrubOverlayTable, scrub: &InspectorPosScrub, now: Instant) {
    if scrub.entity_id == 0 {
        return;
    }
    if !scrub.x.is_finite() || !scrub.y.is_finite() || !scrub.z.is_finite() {
        return;
    }
    if scrub.dirty_mask & scrub_dirty::ROT != 0 {
        if !scrub.qx.is_finite()
            || !scrub.qy.is_finite()
            || !scrub.qz.is_finite()
            || !scrub.qw.is_finite()
        {
            return;
        }
        let len_sq =
            scrub.qx * scrub.qx + scrub.qy * scrub.qy + scrub.qz * scrub.qz + scrub.qw * scrub.qw;
        if !len_sq.is_finite() || len_sq <= 1e-12 {
            return;
        }
    }
    if (scrub.dirty_mask & scrub_dirty::SCALE_X != 0 && (!scrub.sx.is_finite() || scrub.sx <= 0.0))
        || (scrub.dirty_mask & scrub_dirty::SCALE_Y != 0
            && (!scrub.sy.is_finite() || scrub.sy <= 0.0))
        || (scrub.dirty_mask & scrub_dirty::SCALE_Z != 0
            && (!scrub.sz.is_finite() || scrub.sz <= 0.0))
    {
        return;
    }
    table.note(
        scrub.entity_id,
        ScrubOverlay {
            x: scrub.x,
            y: scrub.y,
            z: scrub.z,
            qx: scrub.qx,
            qy: scrub.qy,
            qz: scrub.qz,
            qw: scrub.qw,
            sx: scrub.sx,
            sy: scrub.sy,
            sz: scrub.sz,
            dirty_mask: scrub.dirty_mask,
            scrub_seq: scrub.scrub_seq,
            session_pub: scrub.session_pub.clone(),
            updated_at: now,
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub fn spawn_scrub_gate(
    session: zenoh::Session,
    scrub_key_expr: String,
    room_id: String,
    room_aead: room_aead::SharedRoomAead,
    sessions: Arc<Mutex<SessionTable>>,
    overlays: SharedScrubOverlays,
) -> Result<()> {
    let subscriber = session
        .declare_subscriber(scrub_key_expr.clone())
        .wait()
        .map_err(|e| anyhow!("declare_subscriber scrub failed: {e}"))?;

    thread::Builder::new()
        .name("zenoh-scrub".into())
        .spawn(move || {
            let _session = session;
            log::info!(
                "subscribed to {scrub_key_expr} (AEAD InspectorScrub + session Ed25519 · x012a)"
            );
            while let Ok(sample) = subscriber.recv() {
                let bytes: ZBytes = sample.payload().clone();
                if wire_aead::check_aead_envelope_bytes(AeadKind::InspectorScrub, bytes.len())
                    .is_err()
                {
                    continue;
                }
                let envelope = bytes.to_bytes();
                let payload = match room_aead::open_shared(
                    &room_aead,
                    &room_id,
                    AeadKind::InspectorScrub,
                    envelope.as_ref(),
                ) {
                    Ok(pt) => pt,
                    Err(_) => continue,
                };
                if check_payload_bytes(WireClass::Input, payload.len()).is_err() {
                    continue;
                }
                let Ok(scrub) = InspectorPosScrub::decode(payload.as_ref()) else {
                    continue;
                };
                if check_inspector_pos_scrub(&scrub).is_err() {
                    continue;
                }
                if scrub.room_id != room_id {
                    continue;
                }
                if scrub.session_pub.len() != PUBLIC_KEY_LENGTH {
                    continue;
                }
                if verify_inspector_pos_scrub(&scrub).is_err() {
                    continue;
                }
                {
                    let Ok(table) = sessions.lock() else {
                        continue;
                    };
                    if !table.is_bound(&scrub.session_pub) {
                        continue;
                    }
                }
                let Ok(mut overlays) = overlays.lock() else {
                    continue;
                };
                accept_scrub(&mut overlays, &scrub, Instant::now());
            }
        })
        .map_err(|e| anyhow!("spawn zenoh-scrub: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::scrub_dirty;

    fn pose_at(x: f64, y: f64, z: f64) -> Pose {
        Pose {
            x,
            y,
            z,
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
            holder: 0,
        }
    }

    fn make_overlay(
        x: f64,
        y: f64,
        z: f64,
        dirty_mask: u32,
        scrub_seq: u64,
        session_pub: Vec<u8>,
        updated_at: Instant,
    ) -> ScrubOverlay {
        ScrubOverlay {
            x,
            y,
            z,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            sx: 1.0,
            sy: 1.0,
            sz: 1.0,
            dirty_mask,
            scrub_seq,
            session_pub,
            updated_at,
        }
    }

    #[test]
    fn note_keeps_newer_seq_same_session() {
        let mut table = ScrubOverlayTable::default();
        let pub_bytes = vec![1u8; 32];
        table.note(
            10,
            make_overlay(
                1.0,
                2.0,
                3.0,
                scrub_dirty::X,
                2,
                pub_bytes.clone(),
                Instant::now(),
            ),
        );
        table.note(
            10,
            make_overlay(
                9.0,
                2.0,
                3.0,
                scrub_dirty::X,
                1,
                pub_bytes.clone(),
                Instant::now(),
            ),
        );
        assert_eq!(table.by_entity[&10].x, 1.0);
        table.note(
            10,
            make_overlay(5.0, 2.0, 3.0, scrub_dirty::X, 3, pub_bytes, Instant::now()),
        );
        assert_eq!(table.by_entity[&10].x, 5.0);
    }

    #[test]
    fn apply_dirty_axes_only() {
        let mut pose = pose_at(0.0, 0.0, 0.0);
        let overlay = make_overlay(
            1.5,
            2.5,
            3.5,
            scrub_dirty::X | scrub_dirty::Z,
            1,
            vec![0; 32],
            Instant::now(),
        );
        apply_dirty_axes(&mut pose, &overlay);
        assert_eq!(pose.x, 1.5);
        assert_eq!(pose.y, 0.0);
        assert_eq!(pose.z, 3.5);
    }

    #[test]
    fn apply_rot_and_scale_dirty_axes_normalizes_and_clamps() {
        let mut pose = pose_at(0.0, 0.0, 0.0);
        let mut overlay = make_overlay(
            0.0,
            0.0,
            0.0,
            scrub_dirty::ROT | scrub_dirty::SCALE_X | scrub_dirty::SCALE_Z,
            1,
            vec![0; 32],
            Instant::now(),
        );
        overlay.qx = 0.0;
        overlay.qy = 2.0;
        overlay.qz = 0.0;
        overlay.qw = 2.0;
        overlay.sx = 2.5;
        overlay.sy = 9.0; // not dirty
        overlay.sz = 500.0; // clamped to SCRUB_SCALE_MAX

        apply_dirty_axes(&mut pose, &overlay);
        let expected_q = std::f64::consts::FRAC_1_SQRT_2;
        assert!((pose.qy - expected_q).abs() < 1e-6);
        assert!((pose.qw - expected_q).abs() < 1e-6);
        assert_eq!(pose.sx, 2.5);
        assert_eq!(pose.sy, 1.0);
        assert_eq!(pose.sz, SCRUB_SCALE_MAX);
    }

    #[test]
    fn accept_scrub_rejects_degenerate_rot_and_non_positive_scale() {
        let mut table = ScrubOverlayTable::default();
        let now = Instant::now();
        let bad_rot = InspectorPosScrub {
            entity_id: 5,
            dirty_mask: scrub_dirty::ROT,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 0.0,
            ..Default::default()
        };
        accept_scrub(&mut table, &bad_rot, now);
        assert!(table.by_entity.is_empty());

        let bad_scale = InspectorPosScrub {
            entity_id: 5,
            dirty_mask: scrub_dirty::SCALE_Y,
            sy: 0.0,
            ..Default::default()
        };
        accept_scrub(&mut table, &bad_scale, now);
        assert!(table.by_entity.is_empty());

        let ok = InspectorPosScrub {
            entity_id: 5,
            dirty_mask: scrub_dirty::ROT | scrub_dirty::SCALE_Y,
            qw: 1.0,
            sy: 2.0,
            ..Default::default()
        };
        accept_scrub(&mut table, &ok, now);
        assert_eq!(table.by_entity[&5].sy, 2.0);
    }

    #[test]
    fn ttl_expires() {
        let mut table = ScrubOverlayTable::default();
        let old = Instant::now() - SCRUB_OVERLAY_TTL - Duration::from_millis(1);
        table.note(
            7,
            make_overlay(1.0, 0.0, 0.0, scrub_dirty::X, 1, vec![0; 32], old),
        );
        table.expire(Instant::now());
        assert!(table.by_entity.is_empty());
    }

    #[test]
    fn clear_entity_removes_overlay() {
        let mut table = ScrubOverlayTable::default();
        table.note(
            3,
            make_overlay(
                1.0,
                0.0,
                0.0,
                scrub_dirty::X,
                1,
                vec![0; 32],
                Instant::now(),
            ),
        );
        table.clear_entity(3);
        assert!(table.by_entity.is_empty());
    }

    #[test]
    fn apply_to_poses_drops_descendant_scrub_when_ancestor_is_grabbed() {
        use crate::sim::LocoMode;
        use alchemy_protocol::{SceneEntry, SCENE_FLAG_GRABBABLE, USER_ROOT_ENTITY_FIRST};
        let entries = vec![
            SceneEntry {
                entity_id: USER_ROOT_ENTITY_FIRST,
                ..Default::default()
            },
            SceneEntry {
                entity_id: 10,
                x: 0.0,
                y: 1.0,
                z: 0.0,
                half_extent: 0.5,
                flags: SCENE_FLAG_GRABBABLE,
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
                parent_entity_id: 0,
                ..Default::default()
            },
            SceneEntry {
                entity_id: 11,
                x: 1.0,
                y: 1.0,
                z: 0.0,
                half_extent: 0.25,
                flags: SCENE_FLAG_GRABBABLE,
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
                parent_entity_id: 10,
                ..Default::default()
            },
        ];
        let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, 5.0);
        // Slot 0 grabs parent entity 10 -> child 11 is in a grabbed subtree.
        world.apply_grab(0, true, 10, (0.0, 1.0, 0.0));
        assert!(world.is_in_grabbed_subtree(10));
        assert!(world.is_in_grabbed_subtree(11));

        let mut table = ScrubOverlayTable::default();
        table.note(
            11,
            make_overlay(
                99.0,
                1.0,
                0.0,
                scrub_dirty::X,
                1,
                vec![0; 32],
                Instant::now(),
            ),
        );
        let mut poses = vec![(10, pose_at(0.0, 1.0, 0.0)), (11, pose_at(1.0, 1.0, 0.0))];
        table.apply_to_poses(Instant::now(), &world, &mut poses);
        // Descendant POS scrub must be discarded so parent Grab authority always wins.
        assert!((poses[1].1.x - 1.0).abs() < 1e-6);
        assert!(!table.by_entity.contains_key(&11));

        // Reverse direction: release parent, grab child 11 -> parent 10 POS scrub must also be dropped.
        world.apply_grab(0, false, 10, (0.0, 1.0, 0.0));
        world.apply_grab(0, true, 11, (1.0, 1.0, 0.0));
        assert!(world.is_grabbed_or_has_grabbed_relative(10));
        assert!(world.is_grabbed_or_has_grabbed_relative(11));
        table.note(
            10,
            make_overlay(
                77.0,
                1.0,
                0.0,
                scrub_dirty::X,
                2,
                vec![0; 32],
                Instant::now(),
            ),
        );
        table.apply_to_poses(Instant::now(), &world, &mut poses);
        assert!((poses[0].1.x - 0.0).abs() < 1e-6);
        assert!(!table.by_entity.contains_key(&10));
    }

    #[test]
    fn scale_only_scrub_applies_while_grabbed() {
        use crate::sim::LocoMode;
        use alchemy_protocol::{SceneEntry, SCENE_FLAG_GRABBABLE, USER_ROOT_ENTITY_FIRST};
        let entries = vec![
            SceneEntry {
                entity_id: USER_ROOT_ENTITY_FIRST,
                ..Default::default()
            },
            SceneEntry {
                entity_id: 10,
                x: 0.0,
                y: 1.0,
                z: 0.0,
                half_extent: 0.5,
                flags: SCENE_FLAG_GRABBABLE,
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
                parent_entity_id: 0,
                ..Default::default()
            },
        ];
        let mut world = PhysicsWorld::from_entries(&entries, LocoMode::Noclip, 5.0);
        world.apply_grab(0, true, 10, (0.0, 1.0, 0.0));
        assert!(world.is_grabbed_or_has_grabbed_relative(10));

        let mut table = ScrubOverlayTable::default();
        let mut overlay = make_overlay(
            0.0,
            1.0,
            0.0,
            scrub_dirty::SCALE_X | scrub_dirty::SCALE_Y | scrub_dirty::SCALE_Z,
            1,
            vec![0; 32],
            Instant::now(),
        );
        overlay.sx = 2.5;
        overlay.sy = 2.5;
        overlay.sz = 2.5;
        table.note(10, overlay);
        let mut poses = vec![(10, pose_at(0.0, 1.0, 0.0))];
        table.apply_to_poses(Instant::now(), &world, &mut poses);
        assert!((poses[0].1.sx - 2.5).abs() < 1e-6);
        assert!((poses[0].1.x - 0.0).abs() < 1e-6);
        assert!(table.by_entity.contains_key(&10));
    }
}
