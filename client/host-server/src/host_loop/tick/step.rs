//! Top-level [`HostLoop::tick`] orchestration sequence.

use std::time::{Duration, Instant};

use crate::inventory_despawn;
use crate::network_worker::{ManifestJob, ManifestReason, PresenceJob};
use crate::presence::{lock_or_fatal, PRESENCE_SLOT_TTL};

use super::super::gate_pose::{
    fill_acked_intent_seq_from_overlays, read_publish_gate, take_manifest_if_newer,
};
use super::super::{HostLoop, MANIFEST_REPUBLISH, PRESENCE_REPUBLISH};

impl HostLoop {
    /// `now` is the **publish-gate clock**. Pass the pre-sleep sample (legacy contract) so
    /// hard-expiry does not advance by up to one physics period relative to pre-x0099.
    pub(crate) fn tick(&mut self, now: Instant) {
        // SoftLease + Trash GC clock (x00e2 / S13); independent of tip / scene_rev.
        let host_epoch = self
            .publish_snapshot
            .read()
            .map(|g| g.host_generation)
            .unwrap_or(0);
        let gc_doomed = match self.live_edit.lock() {
            Ok(mut led) => {
                led.host_epoch = host_epoch;
                led.advance_lease_tick()
            }
            Err(_) => {
                log::error!("LiveEditLedger poisoned on SoftLease tick; aborting host");
                std::process::exit(78);
            }
        };
        for eid in gc_doomed {
            self.physics.drop_trashed_backup(eid);
        }
        // P2-4: abandoned overlay-despawn resyncs vs current shared view (later install).
        let _ = inventory_despawn::reconcile_abandoned_overlay_resync(
            &self.shared_scene,
            &self.live_edit,
            &self.force_reseal,
            &self.overlay_resync,
            |id| self.physics.despawn_mesh_entity(id),
        );
        // x00b1: restore in-flight bits from empty/fail puts before this tick's absorb.
        {
            let mut q = self
                .publish_stats
                .wire_dirty_restores
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !q.is_empty() {
                let masks: Vec<_> = q.drain(..).collect();
                drop(q);
                self.physics.restore_wire_dirty_inflight_bits(masks);
            }
        }

        self.drain_spawn_inbox();
        self.drain_despawn_inbox();
        let procedural_box_resync = self.drain_live_edit_inbox();

        // x003d: credentials / seal live on the worker; physics reads gate + hard expiry.
        let pub_snap = read_publish_gate(&self.publish_snapshot, now);
        if !pub_snap.publish_allowed {
            // Keep `last_sent` as last wire view so resume can synthesize removes.
            self.was_publishing = false;
            if self.last_publish_denied_log.elapsed() >= Duration::from_secs(5) {
                log::warn!(
                    "publish paused (credential hard expiry or gate); physics continues, waiting for refresh"
                );
                self.last_publish_denied_log = Instant::now();
            }
        } else if let Some((epoch, rev, bytes)) =
            take_manifest_if_newer(&self.publish_snapshot, self.manifest_epoch)
        {
            self.manifest_bytes = bytes;
            self.manifest_revision = rev;
            self.manifest_epoch = epoch;
            let _ = self.outbound.submit_manifest(ManifestJob {
                bytes: self.manifest_bytes.clone(),
                revision: self.manifest_revision,
                epoch: self.manifest_epoch,
                reason: ManifestReason::Epoch,
            });
            self.last_manifest = Instant::now();
        } else if self.last_manifest.elapsed() >= MANIFEST_REPUBLISH {
            let _ = self.outbound.submit_manifest(ManifestJob {
                bytes: self.manifest_bytes.clone(),
                revision: self.manifest_revision,
                epoch: self.manifest_epoch,
                reason: ManifestReason::Republish,
            });
            self.last_manifest = Instant::now();
        }
        // Stays true across non-net ticks until catch-up runs on a net tick
        // (`was_publishing` is not cleared/set on mid-net).
        let resume_catchup = pub_snap.publish_allowed && !self.was_publishing;

        let tick_now = Instant::now();
        let host_generation = pub_snap.host_generation;
        let (
            by_slot,
            occupied,
            slot_count,
            presence_rev,
            presence_state,
            reclaimed,
            join_assist,
            presence_join_assist,
        ) = {
            let mut g = lock_or_fatal(&self.presence, "presence");
            let freed = g.drain_reclaims(tick_now, PRESENCE_SLOT_TTL);
            let join_assist = g.take_manifest_join_assist();
            let presence_join_assist = if pub_snap.publish_allowed {
                g.take_presence_join_assist()
            } else {
                false
            };
            (
                g.by_slot,
                g.occupied_sub.clone(),
                g.slot_count(),
                g.revision,
                g.to_presence_state(host_generation),
                freed,
                join_assist,
                presence_join_assist,
            )
        };
        // Same snapshot as loco/grab apply — fill scratch now; Frame uses this on net ticks.
        fill_acked_intent_seq_from_overlays(
            &by_slot,
            &occupied,
            slot_count,
            &mut self.acked_scratch,
        );

        self.reclaim_presence_slots(&reclaimed);

        if pub_snap.publish_allowed
            && (presence_rev != self.last_presence_rev
                || presence_join_assist
                || self.last_presence.elapsed() >= PRESENCE_REPUBLISH)
        {
            let republish = presence_rev == self.last_presence_rev;
            let _ = self.outbound.submit_presence(PresenceJob {
                state: presence_state,
                republish,
            });
            self.last_presence_rev = presence_rev;
            self.last_presence = Instant::now();
        }

        if pub_snap.publish_allowed && join_assist {
            let _ = self.outbound.submit_manifest(ManifestJob {
                bytes: self.manifest_bytes.clone(),
                revision: self.manifest_revision,
                epoch: self.manifest_epoch,
                reason: ManifestReason::JoinAssist,
            });
            self.last_manifest = Instant::now();
        }

        self.apply_presence_intents_and_grabs(&occupied, &by_slot, slot_count);

        // S15: run Dual-AST before step_dt on steady ticks (no uncommitted live barrier) so Ring 2
        // transform deltas go through apply_pending_inspector_pos -> step3_hierarchy_resolve ->
        // Arena publish -> wire_dirty absorption in canonical tick order.
        if self.live_awaiting_barrier.is_empty() {
            self.step_dual_ast(&occupied, slot_count);
        }
        self.sync_sim_patches_and_projection(procedural_box_resync);

        let barrier_ok = self.physics.step_dt(self.dt).is_ok();
        self.finish_live_edit_barrier(barrier_ok);

        self.physics_steps = self.physics_steps.wrapping_add(1);
        self.physics_steps_logged += 1;

        let remove_ids: Vec<u32> = reclaimed.iter().map(|(id, _)| *id).collect();
        self.submit_tick_frame(pub_snap, resume_catchup, &occupied, slot_count, remove_ids);
    }
}
