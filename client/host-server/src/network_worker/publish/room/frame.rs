//! Room frame delta/gate/defer handling and fail-closed `put_signed_frame` dispatch.

use super::control::{put_or_die, seal_frame_or_die};
use super::snapshot::{
    catchup_after_publish_gate, snapshot_roster_from_last_sent, warm_snapshot_upserts,
};
use crate::network_worker::coalesce::union_sorted_ids;
use crate::network_worker::publish::cell::{
    apply_last_wire_cell, cell_keyframe_rate_gate_open, materialize_cell_soft_puts,
    plan_cell_frame_buckets, CellPublisherCache,
};
use crate::network_worker::publish::lod::{collect_lod_user_root_entities, LodPublisherCache};
use crate::network_worker::publish::{AuxPublisherCache, FrameDeltaBatch, SoftPutCtx};
use crate::network_worker::{
    pose_changed, to_entity, FrameSample, OutboundHub, Pose, PublishStats, WorkerState,
};
use crate::wire_tick;
use alchemy_protocol::wire_crypto::SigningKey;
use alchemy_protocol::{Entity, RenderFrame};
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Instant;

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

    #[allow(clippy::too_many_arguments)]
    fn refresh_snapshot_cache(
        &self,
        cache: &Mutex<RenderFrame>,
        tick: u64,
        host_time_ms: u64,
        sim_tick: u64,
        acked_intent_seq: &[u64],
        removes: &[u32],
        scene_rev: u64,
        visual_overrides: &[alchemy_protocol::VolatileVisualOverride],
    ) {
        let mut cache = cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.tick = tick;
        cache.host_time_ms = host_time_ms;
        cache.sim_tick = sim_tick;
        cache.redundancy = 0;
        cache.acked_intent_seq = acked_intent_seq.to_vec();
        cache.visual_overrides = visual_overrides.to_vec();
        cache.scene_rev = scene_rev;
        // #359: dirty-authored Frame samples are a subset; late join needs the full roster.
        cache.upserts = snapshot_roster_from_last_sent(&self.last_sent, removes);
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
        visual_overrides: Vec<alchemy_protocol::VolatileVisualOverride>,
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
        let batch = FrameDeltaBatch {
            tick,
            host_time_ms,
            sim_tick,
            scene_rev,
            redundancy: 0,
            upserts: &upserts,
            removes: &removes,
            acked_intent_seq: &acked_intent_seq,
            visual_overrides: &visual_overrides,
        };
        let env = seal_frame_or_die(key, room_id, room_aead, &batch, &mut self.frame_scratch);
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
            upserts.is_empty(),
            &removes,
            &dirty_cells,
            now,
        );
        self.put_lod_after_room(lod_pubs, &ctx, &lod_entities, now);

        apply_last_wire_cell(&mut self.last_wire_cell, &upserts, &removes);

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
        aux_pubs: &mut AuxPublisherCache,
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
            visual_overrides,
            grab_corrects,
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
                c.visual_overrides = self.last_visual_overrides.clone();
                c.scene_rev = scene_rev;
                c.host_sig.clear();
            }
            let remove_ids = removes.clone();
            let preserved_overrides = self.last_visual_overrides.clone();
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
                preserved_overrides,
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
                // Gated: deferred removes stay in last_sent until publish resumes.
                self.refresh_snapshot_cache(
                    cache,
                    tick,
                    host_time_ms,
                    sim_tick,
                    &acked_intent_seq,
                    &[],
                    scene_rev,
                    &visual_overrides,
                );
            } else {
                // No published tick yet — warm poses only; leave tick untouched.
                let mut c = cache.lock().unwrap_or_else(|p| p.into_inner());
                c.host_time_ms = host_time_ms;
                c.sim_tick = sim_tick;
                c.acked_intent_seq = acked_intent_seq;
                c.visual_overrides = visual_overrides;
                c.scene_rev = scene_rev;
                c.upserts = warm_snapshot_upserts(&self.last_sent, poses, dirty_authored);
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

        let overrides_changed = visual_overrides != self.last_visual_overrides;
        if upserts.is_empty()
            && removes.is_empty()
            && visual_overrides.is_empty()
            && !overrides_changed
        {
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
                self.refresh_snapshot_cache(
                    cache,
                    self.net_tick,
                    host_time_ms,
                    sim_tick,
                    &acked_intent_seq,
                    &removes,
                    scene_rev,
                    &visual_overrides,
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
                    acked_intent_seq.clone(),
                    scene_rev,
                    vec![],
                );
                self.put_cell_aux_after_sample(
                    aux_pubs,
                    key,
                    room_id,
                    room_aead,
                    self.last_published_tick.unwrap_or(0),
                    host_time_ms,
                    sim_tick,
                    &acked_intent_seq,
                    &visual_overrides,
                    &grab_corrects,
                    Instant::now(),
                );
                return;
            }
            if let Some(tick) = wire_tick::snapshot_tick_on_empty_hold(self.last_published_tick) {
                self.refresh_snapshot_cache(
                    cache,
                    tick,
                    host_time_ms,
                    sim_tick,
                    &acked_intent_seq,
                    &removes,
                    scene_rev,
                    &visual_overrides,
                );
            }
            self.put_cell_aux_after_sample(
                aux_pubs,
                key,
                room_id,
                room_aead,
                self.last_published_tick.unwrap_or(self.net_tick),
                host_time_ms,
                sim_tick,
                &acked_intent_seq,
                &visual_overrides,
                &grab_corrects,
                Instant::now(),
            );
            return;
        }

        self.refresh_snapshot_cache(
            cache,
            self.net_tick,
            host_time_ms,
            sim_tick,
            &acked_intent_seq,
            &removes,
            scene_rev,
            &visual_overrides,
        );
        let remove_ids = removes.clone();
        self.last_visual_overrides = visual_overrides.clone();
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
            acked_intent_seq.clone(),
            scene_rev,
            visual_overrides.clone(),
        );
        self.put_cell_aux_after_sample(
            aux_pubs,
            key,
            room_id,
            room_aead,
            self.last_published_tick.unwrap_or(0),
            host_time_ms,
            sim_tick,
            &acked_intent_seq,
            &visual_overrides,
            &grab_corrects,
            Instant::now(),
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

fn queue_dirty_inflight_restore(stats: &PublishStats, mask: Option<Vec<u64>>) {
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
