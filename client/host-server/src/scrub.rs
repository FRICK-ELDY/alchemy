//! Inspector POS volatile scrub ingest → Frame overlay (x012a).
//!
//! Guarantees: `…/scrub` AEAD + session Ed25519 + Session-bound; latest-per-entity
//! overlay into wire poses; TTL expiry; Grab-held entity discard; never touches
//! SoftLease / CRDT / sparse / `…/edit`.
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

#[derive(Clone, Debug)]
pub struct ScrubOverlay {
    pub x: f64,
    pub y: f64,
    pub z: f64,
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
            self.by_entity.remove(&id);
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
        let held: Vec<u32> = (0..world.user_root_slot_count())
            .filter_map(|slot| world.grab_entity_id(slot))
            .collect();
        let mut doomed = Vec::new();
        for (&entity_id, overlay) in &self.by_entity {
            if held.contains(&entity_id) {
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
    table.note(
        scrub.entity_id,
        ScrubOverlay {
            x: scrub.x,
            y: scrub.y,
            z: scrub.z,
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

    #[test]
    fn note_keeps_newer_seq_same_session() {
        let mut table = ScrubOverlayTable::default();
        let pub_bytes = vec![1u8; 32];
        table.note(
            10,
            ScrubOverlay {
                x: 1.0,
                y: 2.0,
                z: 3.0,
                dirty_mask: scrub_dirty::X,
                scrub_seq: 2,
                session_pub: pub_bytes.clone(),
                updated_at: Instant::now(),
            },
        );
        table.note(
            10,
            ScrubOverlay {
                x: 9.0,
                y: 2.0,
                z: 3.0,
                dirty_mask: scrub_dirty::X,
                scrub_seq: 1,
                session_pub: pub_bytes.clone(),
                updated_at: Instant::now(),
            },
        );
        assert_eq!(table.by_entity[&10].x, 1.0);
        table.note(
            10,
            ScrubOverlay {
                x: 5.0,
                y: 2.0,
                z: 3.0,
                dirty_mask: scrub_dirty::X,
                scrub_seq: 3,
                session_pub: pub_bytes,
                updated_at: Instant::now(),
            },
        );
        assert_eq!(table.by_entity[&10].x, 5.0);
    }

    #[test]
    fn apply_dirty_axes_only() {
        let mut pose = pose_at(0.0, 0.0, 0.0);
        let overlay = ScrubOverlay {
            x: 1.5,
            y: 2.5,
            z: 3.5,
            dirty_mask: scrub_dirty::X | scrub_dirty::Z,
            scrub_seq: 1,
            session_pub: vec![0; 32],
            updated_at: Instant::now(),
        };
        apply_dirty_axes(&mut pose, &overlay);
        assert_eq!(pose.x, 1.5);
        assert_eq!(pose.y, 0.0);
        assert_eq!(pose.z, 3.5);
    }

    #[test]
    fn ttl_expires() {
        let mut table = ScrubOverlayTable::default();
        let old = Instant::now() - SCRUB_OVERLAY_TTL - Duration::from_millis(1);
        table.note(
            7,
            ScrubOverlay {
                x: 1.0,
                y: 0.0,
                z: 0.0,
                dirty_mask: scrub_dirty::X,
                scrub_seq: 1,
                session_pub: vec![0; 32],
                updated_at: old,
            },
        );
        table.expire(Instant::now());
        assert!(table.by_entity.is_empty());
    }

    #[test]
    fn clear_entity_removes_overlay() {
        let mut table = ScrubOverlayTable::default();
        table.note(
            3,
            ScrubOverlay {
                x: 1.0,
                y: 0.0,
                z: 0.0,
                dirty_mask: scrub_dirty::X,
                scrub_seq: 1,
                session_pub: vec![0; 32],
                updated_at: Instant::now(),
            },
        );
        table.clear_entity(3);
        assert!(table.by_entity.is_empty());
    }
}
