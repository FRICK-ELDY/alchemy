//! Mid-net / net-tick `FrameSample` submission, sim_state cache refresh, and 1 Hz physics log.

use std::time::{Duration, Instant};

use crate::network_worker::FrameSample;
use crate::sim::PhysicsWorld;

use super::super::gate_pose::{fill_wire_poses_from_sim, host_time_ms, PublishGateView};
use super::super::{HostLoop, PHYSICS_PER_NET};

impl HostLoop {
    pub(super) fn submit_tick_frame(
        &mut self,
        pub_snap: PublishGateView,
        resume_catchup: bool,
        occupied: &[Option<String>],
        slot_count: usize,
        remove_ids: Vec<u32>,
    ) {
        if !self.physics_steps.is_multiple_of(PHYSICS_PER_NET) {
            // Still flush removes promptly when reclaim happens between net ticks.
            // Resume catch-up (with synthesized removes) waits for a net tick below.
            // sim_tick/ack stay pose-paired: last net-tick values (do not advance mid-net).
            if !remove_ids.is_empty()
                && pub_snap.publish_allowed
                && !resume_catchup
                && self.outbound.submit_frame(FrameSample {
                    poses: vec![],
                    removes: remove_ids,
                    resume_catchup: false,
                    publish_allowed: true,
                    removes_only: true,
                    host_time_ms: host_time_ms(),
                    sim_tick: self.last_wire_sim_tick,
                    acked_intent_seq: self.last_wire_acked.clone(),
                    dirty_authored: false,
                    dirty_inflight_mask: None,
                    scene_rev: self.live_edit.lock().map(|g| g.tip).unwrap_or(0),
                    visual_overrides: vec![],
                })
            {
                self.publish_stats
                    .coalesce_frames
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            return;
        }

        // Pose sample only on net ticks (delta/encode/put live on zenoh-publish).
        // x0095: recycled scratch — worker / coalesce returns the Vec to the pool.
        // x00b1 / s-1122: SimArena wire_dirty + publish_allowed + !catchup → dirty-authored sample (else full scan).
        let mut all_poses = self.outbound.acquire_poses();
        let dirty_authored =
            pub_snap.publish_allowed && !resume_catchup && self.physics.uses_wire_dirty();
        let dirty_inflight_mask = if dirty_authored {
            self.physics
                .fill_wire_dirty_poses(occupied, slot_count, &mut all_poses)
        } else {
            fill_wire_poses_from_sim(
                &self.physics,
                occupied,
                slot_count,
                &mut self.holder_scratch,
                &mut all_poses,
            );
            None
        };
        // x012a: Inspector scrub preview → Frame only (never CRDT / SoftLease).
        if let Ok(mut overlays) = self.scrub_overlays.lock() {
            overlays.apply_to_poses(Instant::now(), &self.physics, &mut all_poses);
        }
        // Swap filled scratch into `last_wire_acked`; clone once for the Frame sample.
        std::mem::swap(&mut self.last_wire_acked, &mut self.acked_scratch);
        self.last_wire_sim_tick = self.physics_steps;
        let acked_intent_seq = self.last_wire_acked.clone();

        let live_tip = self.live_edit.lock().map(|g| g.tip).unwrap_or(0);
        if self.outbound.submit_frame(FrameSample {
            poses: all_poses,
            removes: remove_ids,
            resume_catchup,
            publish_allowed: pub_snap.publish_allowed,
            removes_only: false,
            host_time_ms: host_time_ms(),
            sim_tick: self.physics_steps,
            acked_intent_seq,
            dirty_authored,
            dirty_inflight_mask,
            scene_rev: live_tip,
            visual_overrides: self.logic_visual_overrides_scratch.clone(),
        }) {
            self.publish_stats
                .coalesce_frames
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // sim_state cache: every other net tick when publishing (~15Hz); avoid 60Hz rebuild.
        if pub_snap.publish_allowed && (self.physics_steps / PHYSICS_PER_NET).is_multiple_of(2) {
            self.refresh_sim_state_cache(pub_snap.host_generation);
        }
        // Catch-up flag is sticky in `coalesce_frame`; clearing local gate latch here is
        // safe even if this sample merges with a later `resume_catchup: false` tick.
        if resume_catchup && pub_snap.publish_allowed {
            self.was_publishing = true;
        }

        self.maybe_log_physics_status(occupied, slot_count);
    }

    fn maybe_log_physics_status(&mut self, occupied: &[Option<String>], slot_count: usize) {
        if self.last_log.elapsed() < Duration::from_secs(1) {
            return;
        }
        let (mx, my, mz) = self.physics.moving_translation();
        let mut roots = String::new();
        for (slot, occupied_sub) in occupied.iter().enumerate().take(slot_count) {
            if occupied_sub.is_none() {
                continue;
            }
            let (ux, uy, uz) = self.physics.user_root_translation(slot);
            let eid = PhysicsWorld::user_root_entity_id(slot);
            let grab = self
                .physics
                .grab_entity_id(slot)
                .map(|id| format!("grab={id}"))
                .unwrap_or_else(|| "grab=-".into());
            if !roots.is_empty() {
                roots.push(' ');
            }
            roots.push_str(&format!("root{eid}=({ux:.3},{uy:.3},{uz:.3}) {grab}"));
        }
        if roots.is_empty() {
            roots.push_str("user_roots=-");
        }
        let w = self.publish_stats.snapshot_and_reset();
        log::info!(
            "physics: steps={} coin=({mx:.3},{my:.3},{mz:.3}) {roots}; xpbd barriers={} pubs={} rows={}; delta: frames={} upsert_entities={} skipped_empty={} coalesce={} net_tick={} cell_ok={} cell_fail={} cell_skip={} lod_ok={} lod_fail={} lod_skip={}",
            self.physics_steps_logged,
            self.physics.barrier_ticks,
            self.physics.publishes,
            self.physics.entity_count(),
            w.publishes,
            w.upsert_entities,
            w.empty_delta_frames,
            w.coalesce_frames,
            w.net_tick,
            w.cell_ok,
            w.cell_fail,
            w.cell_skip,
            w.lod_ok,
            w.lod_fail,
            w.lod_skip,
        );
        self.physics_steps_logged = 0;
        self.last_log = Instant::now();
    }
}
