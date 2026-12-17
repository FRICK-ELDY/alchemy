//! Publish gate evaluation, manifest query snapshot reads, and Sim -> Wire pose projection
//! helpers for [`super::HostLoop`].
//!
//! Guarantees: `read_publish_gate` and `read_manifest_query_snapshot` evaluate hard expiry
//! under a single `HostPublishSnapshot` read lock (no TOCTOU); pose helpers keep wire poses
//! finite and TRS-consistent.
//! Non-guarantees: Zenoh publish or physics stepping (owned by [`super::tick`]).

use std::sync::RwLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use host_server::room_token::{publish_allowed_dual, HostPublishSnapshot};

use crate::network_worker::Pose;
use crate::sim::PhysicsWorld;

/// Physics-facing gate fields (no `manifest_bytes` clone).
#[derive(Clone, Copy, Debug)]
pub(crate) struct PublishGateView {
    pub publish_allowed: bool,
    pub host_generation: u64,
}

pub(crate) fn read_publish_gate(
    snapshot: &RwLock<HostPublishSnapshot>,
    now: Instant,
) -> PublishGateView {
    match snapshot.read() {
        Ok(guard) => PublishGateView {
            // Physics evaluates hard expiry itself so HTTP-bound worker cannot lag the gate.
            // Wall clock covers VM pause where Instant freezes (issue #311).
            publish_allowed: publish_allowed_dual(
                now,
                guard.hard_expire_at,
                std::time::SystemTime::now(),
                guard.hard_expire_wall_at,
                guard.publish_allowed,
            ),
            host_generation: guard.host_generation,
        },
        Err(_) => {
            log::error!("publish snapshot RwLock poisoned; aborting host-server");
            std::process::exit(78);
        }
    }
}

/// Manifest GET (`…/manifest` queryable) gate — same fail-closed shape as snapshot (#306).
///
/// `None` = reply with sealed `manifest_bytes`. `Some(msg)` = `reply_err(msg)`.
pub(crate) fn manifest_query_reply_err(
    publish_allowed: bool,
    manifest_bytes: &[u8],
) -> Option<&'static str> {
    if !publish_allowed {
        Some("manifest unavailable (credential hard expiry)")
    } else if manifest_bytes.is_empty() {
        Some("manifest not ready")
    } else {
        None
    }
}

/// One locked read: publish gate + Manifest body for GET reply (#306; avoid gate/bytes TOCTOU).
pub(crate) fn read_manifest_query_snapshot(
    snapshot: &RwLock<HostPublishSnapshot>,
    now: Instant,
) -> (bool, Vec<u8>) {
    match snapshot.read() {
        Ok(guard) => {
            let publish_allowed = publish_allowed_dual(
                now,
                guard.hard_expire_at,
                std::time::SystemTime::now(),
                guard.hard_expire_wall_at,
                guard.publish_allowed,
            );
            (publish_allowed, guard.manifest_bytes.clone())
        }
        Err(_) => {
            log::error!("publish snapshot RwLock poisoned; aborting host-server");
            std::process::exit(78);
        }
    }
}

/// One locked read: `(epoch, revision, bytes)` when worker advanced past `current_epoch`.
pub(super) fn take_manifest_if_newer(
    snapshot: &RwLock<HostPublishSnapshot>,
    current_epoch: u64,
) -> Option<(u64, u64, Vec<u8>)> {
    match snapshot.read() {
        Ok(guard) => {
            if guard.manifest_epoch != current_epoch {
                Some((
                    guard.manifest_epoch,
                    guard.manifest_revision,
                    guard.manifest_bytes.clone(),
                ))
            } else {
                None
            }
        }
        Err(_) => {
            log::error!("publish snapshot RwLock poisoned; aborting host-server");
            std::process::exit(78);
        }
    }
}

pub(super) fn host_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn pose_with_trs(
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

fn pose_trs_finite(pose: &Pose) -> bool {
    pose.x.is_finite()
        && pose.y.is_finite()
        && pose.z.is_finite()
        && pose.qx.is_finite()
        && pose.qy.is_finite()
        && pose.qz.is_finite()
        && pose.qw.is_finite()
        && pose.sx.is_finite()
        && pose.sy.is_finite()
        && pose.sz.is_finite()
}

fn append_mesh_poses_from_sim(world: &PhysicsWorld, out: &mut Vec<(u32, Pose)>) {
    for id in world.mesh_entity_ids() {
        let Some((t, q)) = world.mesh_pose_for(id) else {
            continue;
        };
        let pose = pose_with_trs(t, q, world.scale_for(id), world.color_for(id));
        if pose_trs_finite(&pose) {
            out.push((id, pose));
        }
    }
}

fn append_empty_node_poses_from_sim(world: &PhysicsWorld, out: &mut Vec<(u32, Pose)>) {
    for id in world.empty_node_entity_ids() {
        // Must use empty_pose_for — mesh_pose_for requires meshes[] and dropped all Empties
        // (s-736: ObjectRoot / view / render never reached client Frame on full-scan).
        let Some((t, q)) = world.empty_pose_for(id) else {
            continue;
        };
        let pose = pose_with_trs(t, q, world.scale_for(id), world.color_for(id));
        if pose_trs_finite(&pose) {
            out.push((id, pose));
        }
    }
}

pub(super) fn fill_wire_poses_from_sim(
    world: &PhysicsWorld,
    occupied: &[Option<String>],
    slot_count: usize,
    holders: &mut Vec<u32>,
    out: &mut Vec<(u32, Pose)>,
) {
    out.clear();
    append_mesh_poses_from_sim(world, out);
    append_empty_node_poses_from_sim(world, out);
    for (slot, occupied_sub) in occupied.iter().enumerate().take(slot_count) {
        if occupied_sub.is_some() {
            out.push((
                PhysicsWorld::user_root_entity_id(slot),
                user_root_pose_from_sim(world, slot),
            ));
        }
    }
    // O(slots): grab → box index → wire holder (avoid O(boxes×slots)).
    holders.clear();
    holders.resize(world.boxes.len(), alchemy_protocol::ENTITY_HOLDER_NONE);
    for slot in 0..slot_count {
        if let Some(box_idx) = world.grabbed_box_index(slot) {
            if box_idx < holders.len() {
                holders[box_idx] = alchemy_protocol::entity_holder_from_slot(slot as u8);
            }
        }
    }
    for (i, (&entity_id, &holder)) in world
        .boxes
        .entity_ids
        .iter()
        .zip(holders.iter())
        .enumerate()
    {
        let mut pose = box_pose_from_sim(world, i);
        pose.holder = holder;
        out.push((entity_id, pose));
    }
}

/// Frame `acked_intent_seq` from the same Presence snapshot as loco/grab overlays.
pub(super) fn fill_acked_intent_seq_from_overlays(
    by_slot: &[crate::presence::PoseOverride],
    occupied: &[Option<String>],
    slot_count: usize,
    out: &mut Vec<u64>,
) {
    out.clear();
    out.resize(slot_count, 0);
    for (slot, occupied_sub) in occupied.iter().enumerate().take(slot_count) {
        if occupied_sub.is_some() {
            out[slot] = by_slot[slot].applied_intent_seq;
        }
    }
}

fn user_root_pose_from_sim(world: &PhysicsWorld, slot: usize) -> Pose {
    let id = PhysicsWorld::user_root_entity_id(slot);
    let (t, q) = world.user_root_pose(slot);
    pose_with_trs(t, q, world.scale_for(id), world.color_for(id))
}

fn box_pose_from_sim(world: &PhysicsWorld, index: usize) -> Pose {
    let id = world.boxes.entity_ids[index];
    let (t, q) = world.box_pose(index);
    pose_with_trs(t, q, world.scale_for(id), world.color_for(id))
}
