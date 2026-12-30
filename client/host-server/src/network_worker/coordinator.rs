//! zenoh-publish spawn + WorkerState shell (x011a).
//!
//! Guarantees: Frame / Manifest / Presence puts stay off the physics thread.
//! Non-guarantees: draining pending jobs on stop(); Manifest logical jobs.

use alchemy_protocol::Entity;
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use super::coalesce::OutboundHub;
use super::publish::{AuxPublisherCache, CellPublisherCache, FrameWireScratch, LodPublisherCache};
use super::types::{NetworkWorkerConfig, NetworkWorkerHandles, Pose, PublishStats};
use crate::pose_delta;
pub(crate) fn to_entity(id: u32, pose: Pose) -> Entity {
    let mut e = alchemy_protocol::entity_trs(
        id,
        pose.x,
        pose.y,
        pose.z,
        [pose.qx, pose.qy, pose.qz, pose.qw],
        [pose.sx, pose.sy, pose.sz],
        pose.r,
        pose.g,
        pose.b,
        pose.a,
    );
    e.holder = pose.holder;
    e
}

pub(crate) fn pose_changed(prev: Pose, next: Pose) -> bool {
    pose_delta::translation_changed([prev.x, prev.y, prev.z], [next.x, next.y, next.z])
        || pose_delta::orientation_changed(
            [prev.qx, prev.qy, prev.qz, prev.qw],
            [next.qx, next.qy, next.qz, next.qw],
        )
        || pose_delta::scale_changed([prev.sx, prev.sy, prev.sz], [next.sx, next.sy, next.sz])
        || prev.holder != next.holder
}

pub(crate) struct WorkerState {
    pub(crate) last_sent: HashMap<u32, Pose>,
    /// Last successfully published delivery cell per entity (x00c2 cell-exit removes).
    pub(crate) last_wire_cell: HashMap<u32, [i32; 3]>,
    pub(crate) net_tick: u64,
    pub(crate) last_published_tick: Option<u64>,
    /// Wall clock of last **successful** lod soft-put batch (x00c7 ≤5 Hz).
    pub(crate) last_lod_put_at: Option<Instant>,
    /// Last successfully published user_root ids per LodCell (roster / exit removes · x00c7).
    pub(crate) last_lod_ids: HashMap<[i32; 3], HashSet<u32>>,
    /// Wall clock of last **attempted** cell keyframe batch (x0107 ≤1 Hz; success or fail).
    /// Empty-delta Room carriage uses this so soft-put total failure cannot flood Room.
    pub(crate) last_cell_keyframe_attempt_at: Option<Instant>,
    /// Wall clock of last **successful** cell keyframe soft-put batch (x0107).
    pub(crate) last_cell_keyframe_at: Option<Instant>,
    /// Last successfully keyframed entity ids per fine cell (roster / exit removes · x0107).
    pub(crate) last_keyframe_ids: HashMap<[i32; 3], HashSet<u32>>,
    /// Removes / catch-up deferred while `publish_allowed == false` (or mid-net
    /// during an in-flight catch-up). Applied on the next allowed Frame.
    pub(crate) deferred_removes: Vec<u32>,
    pub(crate) deferred_catchup: bool,
    /// Last published Dual-AST Ring 2 volatile visual overrides (S24): preserved on
    /// `removes_only` flushes and compared on empty-delta ticks to deliver clear transitions.
    pub(crate) last_visual_overrides: Vec<alchemy_protocol::VolatileVisualOverride>,
    /// Reusable plaintext/ciphertext scratch for 30Hz `AeadKind::Frame` publishing (s-898 / s-941).
    /// Separate from `snapshot_cache` (Protobuf `RenderFrame`).
    pub(in crate::network_worker) frame_scratch: FrameWireScratch,
    /// Last visual-override table successfully put on `…/visual_overrides` (s-1205).
    pub(crate) last_dedicated_overrides: Vec<alchemy_protocol::VolatileVisualOverride>,
    /// Last ack vector successfully put on `…/visual_overrides` (s-1205).
    pub(crate) last_dedicated_acks: Vec<u64>,
    /// Wall clock of last successful dedicated override put (s-1205).
    pub(crate) last_overrides_put_at: Option<Instant>,
    /// True when a change was skipped by the override rate gate (s-1205).
    pub(crate) overrides_put_pending: bool,
}

/// Spawn `zenoh-publish`. Returns hub/stats for the physics loop.
pub fn spawn_network_worker(config: NetworkWorkerConfig) -> Result<NetworkWorkerHandles> {
    let hub = Arc::new(OutboundHub::new());
    let stats = Arc::new(PublishStats::default());

    let hub_w = Arc::clone(&hub);
    let stats_w = Arc::clone(&stats);

    thread::Builder::new()
        .name("zenoh-publish".into())
        .spawn(move || {
            let NetworkWorkerConfig {
                manifest_pub,
                presence_pub,
                frame_pub,
                session,
                wire_cap,
                snapshot_cache,
                host_key,
                room_id,
                room_aead,
            } = config;
            let mut cell_pubs =
                CellPublisherCache::new(session.clone(), room_id.clone(), wire_cap.clone());
            let mut lod_pubs =
                LodPublisherCache::new(session.clone(), room_id.clone(), wire_cap.clone());
            let mut aux_pubs = AuxPublisherCache::new(session, room_id.clone(), wire_cap);
            let mut state = WorkerState {
                last_sent: HashMap::new(),
                last_wire_cell: HashMap::new(),
                net_tick: 0,
                last_published_tick: None,
                last_lod_put_at: None,
                last_lod_ids: HashMap::new(),
                last_cell_keyframe_attempt_at: None,
                last_cell_keyframe_at: None,
                last_keyframe_ids: HashMap::new(),
                deferred_removes: Vec::new(),
                deferred_catchup: false,
                last_visual_overrides: Vec::new(),
                frame_scratch: FrameWireScratch::default(),
                last_dedicated_overrides: Vec::new(),
                last_dedicated_acks: Vec::new(),
                last_overrides_put_at: None,
                overrides_put_pending: false,
            };
            log::info!(
                "network worker ready (Zenoh put off physics thread; AEAD on; cell dirty filter x00c0; cell exit remove x00c2; lod roster+exit soft-put x00c7; cell keyframe ≤1Hz attempt-gated x0107)"
            );
            while let Some((frame, presence, manifest)) = hub_w.take_batch() {
                if let Some(job) = manifest {
                    state.handle_manifest(&manifest_pub, &room_id, &room_aead, job);
                }
                if let Some(job) = presence {
                    state.handle_presence(&presence_pub, &host_key, &room_id, &room_aead, job);
                }
                if let Some(sample) = frame {
                    state.handle_frame(
                        &frame_pub,
                        &mut cell_pubs,
                        &mut lod_pubs,
                        &mut aux_pubs,
                        &host_key,
                        &room_id,
                        &room_aead,
                        &snapshot_cache,
                        &stats_w,
                        sample,
                        &hub_w,
                    );
                }
            }
            log::info!("network worker stopped");
        })
        .context("spawn zenoh-publish")?;

    Ok(NetworkWorkerHandles { hub, stats })
}
