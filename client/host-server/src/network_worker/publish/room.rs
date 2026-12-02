//! Room frame / manifest / presence handling (fail-closed).
//!
//! Guarantees: Room `put` / AEAD seal failure → `process::exit(78)` ([`put_or_die`] /
//! [`seal_or_die`]); cell / lod soft-puts run only **after** Room put succeeded, via
//! [`super::cell`] / [`super::lod`]. Non-guarantees: soft-put reachability.
//!
//! `WorkerState` here: `handle_manifest` / `handle_presence` / `handle_frame` /
//! `put_signed_frame` (Room put → then cell dirty → cell keyframe → lod; see
//! [`super`] module index).

use super::cell::{
    apply_last_wire_cell, cell_keyframe_rate_gate_open, materialize_cell_soft_puts,
    plan_cell_frame_buckets, CellPublisherCache,
};
use super::lod::{collect_lod_user_root_entities, LodPublisherCache};
use super::SoftPutCtx;
use crate::network_worker::coalesce::union_sorted_ids;
use crate::network_worker::{
    pose_changed, to_entity, FrameSample, ManifestJob, ManifestReason, OutboundHub, Pose,
    PresenceJob, PublishStats, WorkerState,
};
use crate::wire_tick;
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{sign_frame, sign_presence, SigningKey};
use alchemy_protocol::{Entity, Message, RenderFrame};
use alchemy_shared_sim::sim_pages::BITMASK_WORDS;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Instant;
use zenoh::Wait;

/// Wire catch-up after publish gate: removes for ids last sent but no longer live,
/// plus full upserts of current poses. Updates `last_sent` to the live set.
pub fn catchup_after_publish_gate(
    last_sent: &mut HashMap<u32, Pose>,
    all_poses: &[(u32, Pose)],
    remove_ids: &mut Vec<u32>,
) -> Vec<Entity> {
    let live: HashSet<u32> = all_poses.iter().map(|(id, _)| *id).collect();
    let mut synthesized: Vec<u32> = last_sent
        .keys()
        .copied()
        .filter(|id| !live.contains(id) && !remove_ids.contains(id))
        .collect();
    synthesized.sort_unstable();
    remove_ids.extend(synthesized);
    let upserts: Vec<_> = all_poses
        .iter()
        .map(|(id, pose)| to_entity(*id, *pose))
        .collect();
    last_sent.clear();
    for &(id, pose) in all_poses {
        last_sent.insert(id, pose);
    }
    upserts
}

fn put_or_die(label: &str, pub_: &zenoh::pubsub::Publisher<'_>, bytes: Vec<u8>) {
    if let Err(e) = pub_.put(bytes).wait() {
        log::error!("{label} publish failed: {e}");
        std::process::exit(78);
    }
}

fn seal_or_die(
    kind: AeadKind,
    room_id: &str,
    room_aead: &host_server::room_aead::SharedRoomAead,
    plaintext: Vec<u8>,
) -> Vec<u8> {
    match host_server::room_aead::seal_shared(room_aead, room_id, kind, &plaintext) {
        Ok(env) => env,
        Err(e) => {
            log::error!("AEAD seal {kind:?} failed: {e}");
            std::process::exit(78);
        }
    }
}

impl WorkerState {
    pub(in crate::network_worker) fn defer_until_allowed(
        &mut self,
        removes: Vec<u32>,
        resume_catchup: bool,
    ) {
        self.deferred_removes =
            union_sorted_ids(std::mem::take(&mut self.deferred_removes), removes);
        self.deferred_catchup |= resume_catchup;
    }

    pub(in crate::network_worker) fn take_deferred(
        &mut self,
        removes: &mut Vec<u32>,
        resume_catchup: &mut bool,
    ) {
        if !self.deferred_removes.is_empty() {
            *removes =
                union_sorted_ids(std::mem::take(&mut self.deferred_removes), removes.clone());
        }
        if self.deferred_catchup {
            *resume_catchup = true;
            self.deferred_catchup = false;
        }
    }

    pub(in crate::network_worker) fn handle_manifest(
        &mut self,
        pub_: &zenoh::pubsub::Publisher<'_>,
        room_id: &str,
        room_aead: &host_server::room_aead::SharedRoomAead,
        job: ManifestJob,
    ) {
        let env = seal_or_die(AeadKind::Manifest, room_id, room_aead, job.bytes);
        put_or_die("manifest", pub_, env);
        match job.reason {
            ManifestReason::Epoch => log::info!(
                "published SceneManifest revision={} (credential worker epoch={})",
                job.revision,
                job.epoch
            ),
            ManifestReason::Republish => log::info!(
                "republished SceneManifest revision={} (late-joiner assist)",
                job.revision
            ),
            ManifestReason::JoinAssist => log::info!(
                "republished SceneManifest revision={} (presence join assist)",
                job.revision
            ),
        }
    }

    pub(in crate::network_worker) fn handle_presence(
        &mut self,
        pub_: &zenoh::pubsub::Publisher<'_>,
        key: &SigningKey,
        room_id: &str,
        room_aead: &host_server::room_aead::SharedRoomAead,
        mut job: PresenceJob,
    ) {
        let n = job.state.assignments.len();
        let rev = job.state.revision;
        sign_presence(key, &mut job.state);
        let env = seal_or_die(
            AeadKind::Presence,
            room_id,
            room_aead,
            job.state.encode_to_vec(),
        );
        put_or_die("presence", pub_, env);
        if job.republish {
            log::info!(
                "republished PresenceState revision={rev} assignments={n} (late-joiner assist)"
            );
        } else {
            log::info!("published PresenceState revision={rev} assignments={n}");
        }
    }

    fn refresh_snapshot_cache(
        cache: &Mutex<RenderFrame>,
        tick: u64,
        host_time_ms: u64,
        sim_tick: u64,
        acked_intent_seq: &[u64],
        poses: &[(u32, Pose)],
        scene_rev: u64,
    ) {
        let mut cache = cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.tick = tick;
        cache.host_time_ms = host_time_ms;
        cache.sim_tick = sim_tick;
        cache.redundancy = 0;
        cache.acked_intent_seq = acked_intent_seq.to_vec();
        cache.scene_rev = scene_rev;
        cache.upserts = poses
            .iter()
            .map(|(id, pose)| to_entity(*id, *pose))
            .collect();
        cache.removes.clear();
        cache.host_sig.clear();
    }

    /// Room frame put (fail-closed) then cell / lod soft-puts (x00be / x00c0 / x00c2 / x00c7 / x0107).
    #[allow(clippy::too_many_arguments)]
    fn put_signed_frame(
        &mut self,
        frame_pub: &zenoh::pubsub::Publisher<'_>,
        cell_pubs: &mut CellPublisherCache,
        lod_pubs: &mut LodPublisherCache,
        key: &SigningKey,
        room_id: &str,
        room_aead: &host_server::room_aead::SharedRoomAead,
        stats: &PublishStats,
        upserts: Vec<Entity>,
        removes: Vec<u32>,
        host_time_ms: u64,
        sim_tick: u64,
        acked_intent_seq: Vec<u64>,
        scene_rev: u64,
    ) {
        let upsert_len = upserts.len() as u64;
        // Plan cell soft-puts before moving into the Room frame (x00c0 / x00c2).
        let (cell_upsert_buckets, cell_remove_buckets) =
            plan_cell_frame_buckets(&upserts, &removes, &self.last_wire_cell);
        let cell_soft_puts =
            materialize_cell_soft_puts(&upserts, cell_upsert_buckets, cell_remove_buckets);
        // Lod uses last_sent (updated before this call) minus Room removes (x00c7).
        let lod_entities = collect_lod_user_root_entities(&self.last_sent, &removes);
        let tick = self.net_tick;
        let mut frame = RenderFrame {
            tick,
            host_time_ms,
            upserts,
            removes,
            host_sig: vec![],
            sim_tick,
            redundancy: 0,
            acked_intent_seq,
            scene_rev,
        };
        sign_frame(key, &mut frame);
        let env = seal_or_die(AeadKind::Frame, room_id, room_aead, frame.encode_to_vec());
        // Room frame is tick authority: fail-closed before cell soft-puts (x00be/x00c0).
        put_or_die("frame", frame_pub, env);

        // Cell / lod soft path after Room success; `acked_intent_seq` stays on Room only.
        let ctx = SoftPutCtx {
            key,
            room_id,
            room_aead,
            stats,
            tick,
            host_time_ms,
            sim_tick,
            scene_rev,
        };
        let dirty_cells = self.put_cell_dirty_after_room(cell_pubs, &ctx, cell_soft_puts);
        let now = Instant::now();
        self.put_cell_keyframe_after_room(
            cell_pubs,
            &ctx,
            frame.upserts.is_empty(),
            &frame.removes,
            &dirty_cells,
            now,
        );
        self.put_lod_after_room(lod_pubs, &ctx, &lod_entities, now);

        apply_last_wire_cell(&mut self.last_wire_cell, &frame.upserts, &frame.removes);

        stats
            .upsert_entities
            .fetch_add(upsert_len, Ordering::Relaxed);
        stats.publishes.fetch_add(1, Ordering::Relaxed);
        self.last_published_tick = Some(self.net_tick);
        self.net_tick = self.net_tick.wrapping_add(1);
        stats.net_tick.store(self.net_tick, Ordering::Relaxed);
    }
    #[allow(clippy::too_many_arguments)]
    pub(in crate::network_worker) fn handle_frame(
        &mut self,
        frame_pub: &zenoh::pubsub::Publisher<'_>,
        cell_pubs: &mut CellPublisherCache,
        lod_pubs: &mut LodPublisherCache,
        key: &SigningKey,
        room_id: &str,
        room_aead: &host_server::room_aead::SharedRoomAead,
        cache: &Mutex<RenderFrame>,
        stats: &PublishStats,
        sample: FrameSample,
        hub: &OutboundHub,
    ) {
        let FrameSample {
            poses,
            mut removes,
            mut resume_catchup,
            publish_allowed,
            removes_only,
            host_time_ms,
            sim_tick,
            acked_intent_seq,
            dirty_authored,
            dirty_inflight_mask,
            scene_rev,
        } = sample;
        // Drop returns the scratch even on early return (x0095).
        let pose_return = PoseScratchReturn { hub, poses };
        let poses = pose_return.as_slice();

        if removes_only {
            if removes.is_empty() {
                return;
            }
            // Gated, or mid-net while catch-up is pending: do not drop removes.
            if !publish_allowed || resume_catchup {
                self.defer_until_allowed(removes, resume_catchup);
                return;
            }
            self.take_deferred(&mut removes, &mut resume_catchup);
            if resume_catchup {
                // Catch-up owns wire repair; keep removes for the net-tick catch-up path.
                self.defer_until_allowed(removes, true);
                return;
            }
            {
                let mut c = cache.lock().unwrap_or_else(|p| p.into_inner());
                c.upserts.retain(|e| !removes.contains(&e.id));
                c.tick = self.net_tick;
                c.host_time_ms = host_time_ms;
                c.sim_tick = sim_tick;
                c.acked_intent_seq = acked_intent_seq.clone();
                c.scene_rev = scene_rev;
                c.host_sig.clear();
            }
            let remove_ids = removes.clone();
            self.put_signed_frame(
                frame_pub,
                cell_pubs,
                lod_pubs,
                key,
                room_id,
                room_aead,
                stats,
                vec![],
                remove_ids,
                host_time_ms,
                sim_tick,
                acked_intent_seq,
                scene_rev,
            );
            for id in &removes {
                self.last_sent.remove(id);
            }
            return;
        }

        // Net-tick path.
        if !publish_allowed {
            // Hold coalesced removes / sticky catch-up until the gate opens again.
            // (Physics also sets was_publishing=false; worker defer is the hard guarantee.)
            self.defer_until_allowed(removes, resume_catchup);
            queue_dirty_inflight_restore(stats, dirty_inflight_mask);
            if let Some(tick) = wire_tick::snapshot_tick_on_empty_hold(self.last_published_tick) {
                Self::refresh_snapshot_cache(
                    cache,
                    tick,
                    host_time_ms,
                    sim_tick,
                    &acked_intent_seq,
                    poses,
                    scene_rev,
                );
            } else {
                // No published tick yet — warm poses only; leave tick untouched.
                let mut c = cache.lock().unwrap_or_else(|p| p.into_inner());
                c.host_time_ms = host_time_ms;
                c.sim_tick = sim_tick;
                c.acked_intent_seq = acked_intent_seq;
                c.scene_rev = scene_rev;
                c.upserts = poses
                    .iter()
                    .map(|(id, pose)| to_entity(*id, *pose))
                    .collect();
                c.removes.clear();
                c.host_sig.clear();
            }
            return;
        }

        self.take_deferred(&mut removes, &mut resume_catchup);

        let mut upserts = Vec::new();
        if resume_catchup {
            log::info!("publish resumed; synthesizing catch-up upserts+removes");
            upserts = catchup_after_publish_gate(&mut self.last_sent, poses, &mut removes);
        } else if dirty_authored {
            // x00b1: dirty mask already selected the set — do not re-filter vs last_sent.
            for &(id, next_pose) in poses {
                upserts.push(to_entity(id, next_pose));
                self.last_sent.insert(id, next_pose);
            }
        } else {
            for &(id, next_pose) in poses {
                let should_send = match self.last_sent.get(&id) {
                    None => true,
                    Some(prev) => pose_changed(*prev, next_pose),
                };
                if should_send {
                    upserts.push(to_entity(id, next_pose));
                    self.last_sent.insert(id, next_pose);
                }
            }
        }

        if upserts.is_empty() && removes.is_empty() {
            stats.empty_delta_frames.fetch_add(1, Ordering::Relaxed);
            // Bits were detached at pack — restore so a later net tick can send them.
            queue_dirty_inflight_restore(stats, dirty_inflight_mask);
            // x0107: empty-delta Room put is keyframe carriage only (≤1 Hz **attempt**).
            // Cheap occupancy check avoids a double `plan_cell_keyframe_puts` here;
            // `put_signed_frame` plans once and stamps `last_cell_keyframe_attempt_at`
            // even when every cell soft-put fails (no physics-Hz Room flood).
            let now = Instant::now();
            if self.last_published_tick.is_some()
                && cell_keyframe_rate_gate_open(self.last_cell_keyframe_attempt_at, now)
                && (!self.last_sent.is_empty() || !self.last_keyframe_ids.is_empty())
            {
                Self::refresh_snapshot_cache(
                    cache,
                    self.net_tick,
                    host_time_ms,
                    sim_tick,
                    &acked_intent_seq,
                    poses,
                    scene_rev,
                );
                self.put_signed_frame(
                    frame_pub,
                    cell_pubs,
                    lod_pubs,
                    key,
                    room_id,
                    room_aead,
                    stats,
                    vec![],
                    vec![],
                    host_time_ms,
                    sim_tick,
                    acked_intent_seq,
                    scene_rev,
                );
                return;
            }
            if let Some(tick) = wire_tick::snapshot_tick_on_empty_hold(self.last_published_tick) {
                Self::refresh_snapshot_cache(
                    cache,
                    tick,
                    host_time_ms,
                    sim_tick,
                    &acked_intent_seq,
                    poses,
                    scene_rev,
                );
            }
            return;
        }

        Self::refresh_snapshot_cache(
            cache,
            self.net_tick,
            host_time_ms,
            sim_tick,
            &acked_intent_seq,
            poses,
            scene_rev,
        );
        let remove_ids = removes.clone();
        self.put_signed_frame(
            frame_pub,
            cell_pubs,
            lod_pubs,
            key,
            room_id,
            room_aead,
            stats,
            upserts,
            remove_ids,
            host_time_ms,
            sim_tick,
            acked_intent_seq,
            scene_rev,
        );
        // Success: drop inflight mask without restore — bits stay detached from acc.
        // Re-dirties absorbed after pack remain in acc (detach only removed the packed set).
        let _ = (dirty_authored, dirty_inflight_mask);
        if !resume_catchup {
            for id in &removes {
                self.last_sent.remove(id);
            }
        }
    }
}

fn queue_dirty_inflight_restore(stats: &PublishStats, mask: Option<[u64; BITMASK_WORDS]>) {
    let Some(mask) = mask else {
        return;
    };
    let mut q = stats
        .wire_dirty_restores
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    q.push(mask);
}

/// Returns pose scratch to the pool when `handle_frame` exits (any path).
struct PoseScratchReturn<'a> {
    hub: &'a OutboundHub,
    poses: Vec<(u32, Pose)>,
}

impl PoseScratchReturn<'_> {
    fn as_slice(&self) -> &[(u32, Pose)] {
        &self.poses
    }
}

impl Drop for PoseScratchReturn<'_> {
    fn drop(&mut self) {
        self.hub.release_poses(std::mem::take(&mut self.poses));
    }
}
