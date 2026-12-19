//! Per-tick physics, Dual-AST Logic evaluation, inbox draining, presence reclaim, and
//! network frame submission (`HostLoop::tick` / `step_dual_ast`).
//!
//! Guarantees: executes one deterministic physics tick sequence (inboxes -> gate/manifest ->
//! reclaim/presence -> intent -> `step_dt` -> mid-net/net submit -> 1Hz log).
//! Non-guarantees: OS sleep / loop pacing (owned by `main`) or Zenoh I/O.

use std::time::{Duration, Instant};

use crate::inventory_despawn;
use crate::inventory_spawn;
use crate::network_worker::{FrameSample, ManifestJob, ManifestReason, PresenceJob};
use crate::presence::{lock_or_fatal, PRESENCE_SLOT_TTL};
use crate::sim::PhysicsWorld;

use super::gate_pose::{
    fill_acked_intent_seq_from_overlays, fill_wire_poses_from_sim, host_time_ms, read_publish_gate,
    take_manifest_if_newer,
};
use super::{HostLoop, MANIFEST_REPUBLISH, PHYSICS_PER_NET, PRESENCE_REPUBLISH};

impl HostLoop {
    /// Evaluate sandboxed Dual-AST reactive Logic and apply Ring 1 / Ring 2 effects (S15/S24).
    fn step_dual_ast(&mut self) {
        self.logic_r1_scratch.clear();
        self.logic_r2_scratch.clear();
        self.logic_visual_overrides_scratch.clear();
        self.logic_ops_scratch.clear();

        let broadcast_tip = {
            let mut led = match self.live_edit.lock() {
                Ok(g) => g,
                Err(_) => {
                    log::error!("LiveEditLedger poisoned on Dual-AST tick; aborting host");
                    std::process::exit(78);
                }
            };
            let split = self.dual_ast.step_split(led.store(), self.dt);
            for eff in split.ring2 {
                match eff {
                    alchemy_shared_sim::VolatileRing2Effect::SetEntityTransformDelta {
                        entity_id,
                        delta_pos_y,
                        delta_yaw_rad,
                    } => {
                        self.logic_r2_scratch
                            .push((*entity_id, *delta_pos_y, *delta_yaw_rad));
                    }
                    // S24: Ring 2 volatile light/emissive overrides bypass Ring 1 CRDT and are
                    // delivered over `RenderFrame.visual_overrides` without bumping `scene_rev`.
                    alchemy_shared_sim::VolatileRing2Effect::SetLightIntensityOverride {
                        component_id,
                        intensity,
                    } => {
                        if intensity.is_finite() {
                            self.logic_visual_overrides_scratch.push(
                                alchemy_protocol::VolatileVisualOverride {
                                    component_id: *component_id,
                                    kind: 1,
                                    v0: *intensity,
                                    v1: 0.0,
                                    v2: 0.0,
                                },
                            );
                        }
                    }
                    alchemy_shared_sim::VolatileRing2Effect::SetMaterialEmissiveOverride {
                        component_id,
                        emissive_rgb,
                    } => {
                        if emissive_rgb.iter().all(|v| v.is_finite()) {
                            self.logic_visual_overrides_scratch.push(
                                alchemy_protocol::VolatileVisualOverride {
                                    component_id: *component_id,
                                    kind: 2,
                                    v0: emissive_rgb[0],
                                    v1: emissive_rgb[1],
                                    v2: emissive_rgb[2],
                                },
                            );
                        }
                    }
                }
            }
            for eff in split.ring1 {
                self.logic_r1_scratch.push(eff.to_logic_effect());
            }
            for eff in &self.logic_r1_scratch {
                if let Some(op) = led.apply_logic_ring1_effect(eff) {
                    self.logic_ops_scratch.push(op);
                }
            }
            if !self.logic_ops_scratch.is_empty() {
                let commit = if let Some(ref pubber) = self.live_commit {
                    pubber.make_host_ops_commit(&self.logic_ops_scratch)
                } else {
                    alchemy_protocol::EditCommit {
                        accepted: true,
                        ops: self.logic_ops_scratch.clone(),
                        ..Default::default()
                    }
                };
                Some(led.bump_tip_sign_and_log(commit))
            } else {
                None
            }
        };

        if let Some(signed) = broadcast_tip {
            if let Some(ref pubber) = self.live_commit {
                pubber.put_signed_commit(&signed);
            }
            self.logic_ops_scratch.clear();
        }

        if !self.logic_r2_scratch.is_empty() {
            for &(eid, dy, yaw) in &self.logic_r2_scratch {
                let _ = self.physics.queue_logic_transform_delta(eid, dy, yaw);
            }
        }
    }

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
        if let Some(ready) = self.spawn_inbox.try_recv() {
            let blake3 = ready.entry.blake3.clone();
            let entry_flags = ready.entry.flags;
            let entry_color = [
                ready.entry.r,
                ready.entry.g,
                ready.entry.b,
                if ready.entry.a == 0.0 {
                    1.0
                } else {
                    ready.entry.a
                },
            ];
            let entry_id = ready.entry.entity_id;
            let entry_blake3 = ready.entry.blake3.clone();
            let entry = ready.entry.clone();
            let edit_proposal = ready.edit_proposal.clone();
            // overlay_entity_ids already set at CAS success (listener / edit-lane).
            match inventory_spawn::apply_ready_spawn(
                ready,
                &self.shared_scene,
                &self.force_reseal,
                |e| self.physics.spawn_mesh_entry(e),
            ) {
                Ok(out) if out.scene_applied && out.physics_ok => {
                    self.finish_spawn_physics_ok(
                        entry_id,
                        entry_flags,
                        entry_color,
                        entry_blake3,
                        &blake3,
                        edit_proposal.as_ref(),
                    );
                }
                Ok(out) if out.scene_applied => {
                    let _ = self.physics.despawn_mesh_entity(entry_id);
                    self.spawn_compensate_overlay_async(entry_id);
                    self.reject_spawn_apply(entry_id, edit_proposal.as_ref());
                    log::warn!(
                        "spawn rolled back entity_id={} blake3={} (xpbd refused; overlay compensate DELETE; reject APPLY if edit)",
                        out.entity_id,
                        &blake3[..8.min(blake3.len())]
                    );
                }
                Ok(out) => {
                    // Stale Ready scene: a newer install may already include this entity.
                    let present = self
                        .shared_scene
                        .read()
                        .map(|s| s.entries.iter().any(|e| e.entity_id == entry_id))
                        .unwrap_or(false);
                    match inventory_spawn::stale_spawn_followup(present) {
                        inventory_spawn::StaleSpawnFollowup::PhysicsOnly => {
                            let physics_ok = self.physics.spawn_mesh_entry(&entry);
                            if physics_ok {
                                self.finish_spawn_physics_ok(
                                    entry_id,
                                    entry_flags,
                                    entry_color,
                                    entry_blake3,
                                    &blake3,
                                    edit_proposal.as_ref(),
                                );
                                log::info!(
                                    "spawn applied entity_id={} blake3={} (stale Ready; shared already had entry; xpbd only)",
                                    out.entity_id,
                                    &blake3[..8.min(blake3.len())]
                                );
                            } else {
                                self.spawn_compensate_overlay_async(entry_id);
                                self.reject_spawn_apply(entry_id, edit_proposal.as_ref());
                                log::warn!(
                                    "spawn rolled back entity_id={} blake3={} (stale Ready; xpbd refused; compensate DELETE)",
                                    out.entity_id,
                                    &blake3[..8.min(blake3.len())]
                                );
                            }
                        }
                        inventory_spawn::StaleSpawnFollowup::CompensateDelete => {
                            self.spawn_compensate_overlay_async(entry_id);
                            self.reject_spawn_apply(entry_id, edit_proposal.as_ref());
                            log::warn!(
                                "spawn stale Ready entity_id={} blake3={} not in shared; compensate DELETE",
                                out.entity_id,
                                &blake3[..8.min(blake3.len())]
                            );
                        }
                    }
                }
                Err(err) => {
                    self.spawn_compensate_overlay_async(entry_id);
                    self.reject_spawn_apply(entry_id, edit_proposal.as_ref());
                    log::warn!("spawn apply failed (compensate DELETE): {err:#}");
                }
            }
        }

        if let Some(ready) = self.despawn_inbox.try_recv() {
            // Resync carries an owned re-fetched scene: handle it by value, never clone.
            let ready = match ready {
                inventory_despawn::ReadyDespawn {
                    entity_id,
                    prepare: inventory_despawn::DespawnPrepare::Resync { world, round },
                    ..
                } => {
                    self.handle_overlay_resync(entity_id, world, round);
                    None
                }
                other => Some(other),
            };
            if let Some(ready) = ready {
                let entity_id = ready.entity_id;
                let edit_proposal = ready.edit_proposal.clone();
                match &ready.prepare {
                    // x0110: sparse-first (Reparent 同型). Failed → tip reject、XPBD 未着手で
                    // SceneStore ↔ EpochSheet 存在集合が一致したまま。
                    inventory_despawn::DespawnPrepare::CanonicalHide => {
                        let despawn_out = match self.live_edit.lock() {
                            Ok(mut led) => led.note_live_despawn(entity_id),
                            Err(_) => {
                                log::error!(
                                    "LiveEditLedger poisoned on canonical despawn; aborting host"
                                );
                                std::process::exit(78);
                            }
                        };
                        match despawn_out {
                            crate::live_edit::NoteLiveDespawn::Failed => {
                                self.reject_edit_apply(edit_proposal.as_ref());
                                log::warn!(
                                "despawn canonical sparse Failed entity_id={entity_id}; no XPBD (existence unchanged)"
                            );
                            }
                            crate::live_edit::NoteLiveDespawn::Trashed { .. } => {
                                let physics_ok = self.physics.despawn_entity_to_trash(entity_id);
                                self.finish_despawn_accept(
                                    entity_id,
                                    physics_ok,
                                    false,
                                    edit_proposal.as_ref(),
                                );
                            }
                            crate::live_edit::NoteLiveDespawn::SessionRecycled => {
                                let physics_ok = self.physics.despawn_mesh_entity(entity_id);
                                self.finish_despawn_accept(
                                    entity_id,
                                    physics_ok,
                                    false,
                                    edit_proposal.as_ref(),
                                );
                            }
                        }
                    }
                    inventory_despawn::DespawnPrepare::Resync { .. } => {
                        // Taken by value before this match; unreachable by construction.
                        log::error!(
                            "despawn Resync reached the borrowed arm entity_id={entity_id}"
                        );
                    }
                    inventory_despawn::DespawnPrepare::Overlay { .. } => {
                        let compensate_entry = ready.compensate_entry.clone();
                        match inventory_despawn::apply_ready_despawn(
                            ready,
                            &self.shared_scene,
                            &self.force_reseal,
                            |id| self.physics.despawn_mesh_entity(id),
                        ) {
                            Ok(out) if out.scene_applied => {
                                self.finish_despawn_apply(
                                    entity_id,
                                    out.physics_ok,
                                    out.overlay_removed,
                                    edit_proposal.as_ref(),
                                    compensate_entry.as_ref(),
                                );
                            }
                            Ok(out) if out.overlay_removed => {
                                // World DELETE already done; shared may be newer without this id.
                                let still_present = self
                                    .shared_scene
                                    .read()
                                    .map(|s| s.entries.iter().any(|e| e.entity_id == entity_id))
                                    .unwrap_or(true);
                                if still_present {
                                    // World already deleted. Keep the overlay mark (so the ledger
                                    // path stays SessionRecycled, not a Save despawn) and converge
                                    // shared / Scene Store / XPBD on the re-fetched world (P2-6).
                                    self.reject_edit_apply(edit_proposal.as_ref());
                                    self.request_overlay_resync(entity_id, 0);
                                    log::warn!(
                                    "despawn overlay DELETE committed but shared still lists entity_id={}; reject APPLY + world resync queued (see inventory_despawn Non-guarantees)",
                                    entity_id
                                );
                                } else {
                                    let physics_ok = self.physics.despawn_mesh_entity(entity_id);
                                    self.finish_despawn_apply(
                                        entity_id,
                                        physics_ok,
                                        true,
                                        edit_proposal.as_ref(),
                                        compensate_entry.as_ref(),
                                    );
                                    log::info!(
                                    "despawn entity_id={} (stale install; shared already without row; xpbd+SessionRecycle)",
                                    entity_id
                                );
                                }
                            }
                            Ok(out) => {
                                self.reject_edit_apply(edit_proposal.as_ref());
                                log::warn!(
                                "despawn stale revision skipped entity_id={} (reject APPLY if edit)",
                                out.entity_id
                            );
                            }
                            Err(err) => {
                                self.reject_edit_apply(edit_proposal.as_ref());
                                log::warn!("despawn apply failed entity_id={entity_id}: {err:#}");
                            }
                        }
                    }
                }
            }
        }

        // x00b3: drain live Ready → FrameBridge. Tip/Commit only after barrier Ok.
        // On queue failure: LIFO-rollback + reject the failed op **and** the rest of
        // this drain (edit thread already applied them to the ledger; continuing
        // would desync SSoT vs FrameBridge on dependent Reparents).
        const LIVE_EDIT_DRAIN_MAX: usize = 8;
        debug_assert!(self.live_awaiting_barrier.is_empty());
        self.live_awaiting_barrier.clear();
        let mut batch = self.live_inbox.try_recv_n(LIVE_EDIT_DRAIN_MAX);
        let mut fail_at: Option<(usize, String, u32)> = None;
        // s-728: Create/Prefab/Batch may materialize empties after Attach SimPatches were
        // already drained (unmapped discard). Resync after successful spawn this tick.
        let mut procedural_box_resync = false;
        for (i, ready) in batch.iter().enumerate() {
            let queue_ok = match ready {
                crate::live_edit::ReadyLiveEdit::Reparent { op, .. } => self
                    .physics
                    .queue_live_reparent(op.child_entity_id, op.new_parent_entity_id),
                crate::live_edit::ReadyLiveEdit::SetField { ops, .. } => {
                    // x00f4: POS multi-op is verify-all-then-queue (no partial pending_pos).
                    self.physics.queue_live_set_field_ops(ops)
                }
                crate::live_edit::ReadyLiveEdit::Duplicate { plan, offset, .. } => {
                    self.physics.spawn_duplicate_subtree(plan, *offset)
                }
                crate::live_edit::ReadyLiveEdit::CreateNode {
                    entity_id,
                    parent_entity_id,
                    pose,
                    flags,
                    half_extent,
                    primitive_kind,
                    ..
                } => self.physics.spawn_created_node(
                    *entity_id,
                    *parent_entity_id,
                    *pose,
                    *flags,
                    *half_extent,
                    *primitive_kind,
                ),
                crate::live_edit::ReadyLiveEdit::RestoreFromTrash {
                    entity_id,
                    restore_parent,
                    ..
                } => self
                    .physics
                    .restore_trashed_entity(*entity_id, *restore_parent),
                crate::live_edit::ReadyLiveEdit::SpawnPrefab {
                    plan,
                    poses,
                    offset,
                    metas,
                    ..
                } => self
                    .physics
                    .spawn_prefab_subtree(plan, poses, *offset, metas),
                crate::live_edit::ReadyLiveEdit::Batch { physics_ops, .. } => {
                    Self::apply_batch_physics(&mut self.physics, physics_ops)
                }
            };
            if let Err(e) = queue_ok {
                // POS/ROT/SCALE Epoch hash miss → STALE (same vocabulary as FLAGS expected_hash).
                let reason = if matches!(e, "stale pose" | "stale rot" | "stale scale") {
                    alchemy_protocol::edit_reject::STALE_PRECONDITION
                } else {
                    alchemy_protocol::edit_reject::APPLY
                };
                fail_at = Some((i, e.to_string(), reason));
                break;
            }
            match ready {
                crate::live_edit::ReadyLiveEdit::CreateNode { .. }
                | crate::live_edit::ReadyLiveEdit::SpawnPrefab { .. }
                | crate::live_edit::ReadyLiveEdit::Duplicate { .. }
                | crate::live_edit::ReadyLiveEdit::RestoreFromTrash { .. } => {
                    procedural_box_resync = true;
                }
                // Only CreateNode materializes empties; Reparent/SetField-only batches skip.
                crate::live_edit::ReadyLiveEdit::Batch { physics_ops, .. }
                    if physics_ops.iter().any(|op| {
                        matches!(op, crate::live_edit::BatchPhysicsOp::CreateNode { .. })
                    }) =>
                {
                    procedural_box_resync = true;
                }
                _ => {}
            }
        }
        if let Some((fail_idx, err, reject_reason)) = fail_at {
            let reject_tail: Vec<_> = batch.split_off(fail_idx);
            let reject_n = reject_tail.len();
            let queued_n = batch.len();
            let tip = match self.live_edit.lock() {
                Ok(mut led) => {
                    // Policy: tip unchanged + reject even if some rollbacks fail
                    // (rollback_mirrors already logs; count surfaced here).
                    let mut rb_fail = 0usize;
                    for ready in reject_tail.iter().rev() {
                        if !led.rollback_mirrors(ready) {
                            rb_fail += 1;
                        }
                    }
                    if rb_fail > 0 {
                        log::warn!(
                            "live edit queue-fail rollback: {rb_fail}/{reject_n} compensating apply(s) failed; tip unchanged, reject still published"
                        );
                    }
                    led.tip
                }
                Err(_) => {
                    log::error!("LiveEditLedger poisoned on queue fail; aborting host");
                    std::process::exit(78);
                }
            };
            for ready in reject_tail.iter().rev() {
                if let crate::live_edit::ReadyLiveEdit::SpawnPrefab {
                    registered_world_ids,
                    ..
                } = ready
                {
                    for &eid in registered_world_ids.iter().rev() {
                        self.spawn_compensate_overlay_async(eid);
                    }
                }
            }
            let pubber = self.require_live_commit();
            // Only the failing head keeps the specific reason (e.g. STALE); the
            // rest of the abort tail were cancelled, not independently stale.
            for (j, ready) in reject_tail.iter().enumerate() {
                let reason = if j == 0 {
                    reject_reason
                } else {
                    alchemy_protocol::edit_reject::APPLY
                };
                pubber.publish_reject(ready.proposal(), reason, tip);
            }
            log::warn!(
                "live edit queue failed ({err}); LIFO rolled back {reject_n} drain op(s) + head reject reason={reject_reason} (tip={tip}; kept {queued_n} queued)"
            );
        }
        self.live_awaiting_barrier = batch;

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

        for (entity_id, sub) in &reclaimed {
            let slot = (entity_id - crate::sim::USER_ROOT_ENTITY_FIRST) as usize;
            self.physics.release_slot(slot);
            if let Some(Some((held_eid, held_actor))) =
                self.slot_grab_leases.get_mut(slot).map(Option::take)
            {
                lock_or_fatal(&self.live_edit, "live_edit")
                    .release_grab_lease(held_eid, held_actor);
            }
            // Do not mutate `last_sent` here: it is the last wire view. Removals are
            // applied when removes are published, or wholesale on resume catch-up.
            if !sub.is_empty() {
                let removed = lock_or_fatal(&self.sessions, "sessions").remove_by_sub(sub);
                let mut rates = lock_or_fatal(&self.intent_rates, "intent_rate");
                rates.forget_sub(sub);
                rates.forget_session_pubs(&removed);
            }
        }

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

        // S14: Grab ↔ SoftLease unified arbitration (subtree mutual exclusion).
        // Zero-alloc steady path; lock `live_edit` at most once per tick across all slots.
        self.stale_grab_leases_scratch.clear();
        if self.slot_grab_leases.len() > slot_count {
            self.stale_grab_leases_scratch
                .extend(self.slot_grab_leases.drain(slot_count..).flatten());
        } else if self.slot_grab_leases.len() < slot_count {
            self.slot_grab_leases.resize(slot_count, None);
        }
        // Check if any slot needs a fresh grab start check or release/renewal this tick.
        let renew_due = self.physics_steps.is_multiple_of(30);
        let mut need_live_edit_lock = !self.stale_grab_leases_scratch.is_empty();
        for (slot, (occupied_sub, &overlay)) in occupied
            .iter()
            .zip(by_slot.iter())
            .take(slot_count)
            .enumerate()
        {
            if occupied_sub.is_none() {
                if self.slot_grab_leases[slot].is_some() {
                    need_live_edit_lock = true;
                }
                continue;
            }
            if overlay.active {
                self.physics
                    .apply_user_intent(slot, overlay.x, overlay.y, overlay.z, self.dt);
            }
            let prev_held = self.physics.grab_entity_id(slot);
            if (prev_held.is_none() && overlay.grab && overlay.grab_entity_id != 0)
                || (prev_held.is_some() && (!overlay.grab || renew_due))
                || self.slot_grab_leases[slot].map(|(e, _)| e) != prev_held
            {
                need_live_edit_lock = true;
            }
        }

        if need_live_edit_lock {
            let mut led = lock_or_fatal(&self.live_edit, "live_edit");
            for (stale_eid, stale_actor) in self.stale_grab_leases_scratch.drain(..) {
                led.release_grab_lease(stale_eid, stale_actor);
            }
            for (slot, (occupied_sub, &overlay)) in occupied
                .iter()
                .zip(by_slot.iter())
                .take(slot_count)
                .enumerate()
            {
                let Some(sub) = occupied_sub.as_deref() else {
                    if let Some((prev_eid, prev_actor)) = self.slot_grab_leases[slot].take() {
                        led.release_grab_lease(prev_eid, prev_actor);
                    }
                    continue;
                };
                let actor_id = alchemy_shared_sim::actor_id_from_sub(sub);
                let prev_held = self.physics.grab_entity_id(slot);
                // s-736: +B ObjectRoot may still be Empty until Collider attach sync — promote now
                // so Intent GRAB is not silently dropped (client then Snap/host-reject).
                if overlay.grab
                    && prev_held.is_none()
                    && overlay.grab_entity_id != 0
                    && self
                        .physics
                        .entity_index_for_grab_diag(overlay.grab_entity_id)
                        .is_none()
                {
                    self.physics.sync_procedural_box_projection(led.store());
                }
                let allow_start = if overlay.grab
                    && prev_held.is_none()
                    && overlay.grab_entity_id != 0
                    && actor_id != 0
                {
                    led.grab_lease_allows(overlay.grab_entity_id, actor_id)
                } else {
                    true
                };
                self.physics.apply_grab_with_rot_gated(
                    slot,
                    overlay.grab,
                    overlay.grab_entity_id,
                    (overlay.aim_x, overlay.aim_y, overlay.aim_z),
                    overlay.grab_rot,
                    allow_start,
                );
                let now_held = self.physics.grab_entity_id(slot);
                let prev_lease = self.slot_grab_leases[slot];
                let next_lease = now_held
                    .filter(|_| actor_id != 0)
                    .map(|eid| (eid, actor_id));
                if prev_lease != next_lease {
                    if let Some((prev_eid, prev_actor)) = prev_lease {
                        led.release_grab_lease(prev_eid, prev_actor);
                    }
                    if let Some((eid, aid)) = next_lease {
                        if led.refresh_grab_lease(eid, aid).is_ok() {
                            self.slot_grab_leases[slot] = Some((eid, aid));
                        } else {
                            self.physics.release_grab_for_slot(slot);
                            self.slot_grab_leases[slot] = None;
                        }
                    } else {
                        self.slot_grab_leases[slot] = None;
                    }
                } else if renew_due {
                    if let Some((eid, aid)) = next_lease {
                        if !led.renew_held_grab_lease(eid, aid)
                            && led.refresh_grab_lease(eid, aid).is_err()
                        {
                            self.physics.release_grab_for_slot(slot);
                            self.slot_grab_leases[slot] = None;
                        }
                    }
                }
            }
        } else {
            // Fast steady path: no lease changes or TTL renewal needed this tick.
            for (slot, (occupied_sub, &overlay)) in occupied
                .iter()
                .zip(by_slot.iter())
                .take(slot_count)
                .enumerate()
            {
                if occupied_sub.is_none() {
                    continue;
                }
                self.physics.apply_grab_with_rot_gated(
                    slot,
                    overlay.grab,
                    overlay.grab_entity_id,
                    (overlay.aim_x, overlay.aim_y, overlay.aim_z),
                    overlay.grab_rot,
                    true,
                );
            }
        }
        // S15: run Dual-AST before step_dt on steady ticks (no uncommitted live barrier) so Ring 2
        // transform deltas go through apply_pending_inspector_pos -> step3_hierarchy_resolve ->
        // Arena publish -> MVCC wire dirty in canonical tick order.
        if self.live_awaiting_barrier.is_empty() {
            self.step_dual_ast();
        }
        // S26 / s-773: drain any Ring 1 -> Ring 2 SimPatch diffs and observe
        // `component_projection_rev` (covers spatial-authoring components like Material /
        // ObjectRoot whose Attach/Detach/Enabled emit no SimPatch) before stepping physics.
        let (sim_patches, store_proj_rev) = match self.live_edit.lock() {
            Ok(mut led) => (
                led.drain_sim_patches(),
                led.store().component_projection_rev(),
            ),
            Err(_) => {
                log::error!("LiveEditLedger poisoned before SimPatch drain; aborting host");
                std::process::exit(78);
            }
        };
        let mut needs_box_sync = store_proj_rev != self.last_synced_component_projection_rev;
        if !sim_patches.is_empty() {
            let _ = self.physics.apply_sim_patches(&sim_patches);
            // s-715: empty→CuboidBoxes / grab mirror after Arena summary + procedural box patches.
            // s-735: SetParent / FreeSlot change exclusive ObjectRoot scope → demote/Size.
            if !needs_box_sync {
                needs_box_sync = sim_patches.iter().any(|p| {
                    matches!(
                        p,
                        alchemy_shared_sim::SimPatch::SetAttachedBits { .. }
                            | alchemy_shared_sim::SimPatch::SetEnabledBits { .. }
                            | alchemy_shared_sim::SimPatch::SetProceduralBounds { .. }
                            | alchemy_shared_sim::SimPatch::SetParent { .. }
                            | alchemy_shared_sim::SimPatch::FreeSlot { .. }
                    )
                });
            }
        }
        // s-728 / s-735 / s-773: also resync after Create/Prefab/Duplicate/Restore this tick,
        // and while Empties still await promote (Attach patches drained before entity_rows are
        // discarded with no retry). Polling uses `has_pending_procedural_box_empties`
        // so transform-only children under a projected ObjectRoot do not force O(scene)
        // every Live tick forever. Hierarchy & spatial component edits sync via
        // `component_projection_rev` / SetParent / FreeSlot above.
        if needs_box_sync || procedural_box_resync {
            match self.live_edit.lock() {
                Ok(led) => {
                    self.physics.sync_procedural_box_projection(led.store());
                    self.last_synced_component_projection_rev =
                        led.store().component_projection_rev();
                }
                Err(_) => {
                    log::error!(
                        "LiveEditLedger poisoned before procedural box sync; aborting host"
                    );
                    std::process::exit(78);
                }
            }
        } else if self.physics.has_empty_nodes() {
            // Cheap short-circuit: no Empties ⇒ no store-backed pending poll / lock.
            match self.live_edit.lock() {
                Ok(led) => {
                    if self.physics.has_pending_procedural_box_empties(led.store()) {
                        self.physics.sync_procedural_box_projection(led.store());
                        self.last_synced_component_projection_rev =
                            led.store().component_projection_rev();
                    }
                }
                Err(_) => {
                    log::error!(
                        "LiveEditLedger poisoned before procedural empty poll; aborting host"
                    );
                    std::process::exit(78);
                }
            }
        }
        let barrier_ok = self.physics.step_dt(self.dt).is_ok();
        let awaiting = std::mem::take(&mut self.live_awaiting_barrier);
        if barrier_ok {
            if !awaiting.is_empty() {
                let mut led = match self.live_edit.lock() {
                    Ok(g) => g,
                    Err(_) => {
                        log::error!("LiveEditLedger poisoned after live barrier Ok; aborting host");
                        std::process::exit(78);
                    }
                };
                let mut signed_to_publish = Vec::with_capacity(awaiting.len());
                let mut scrub_clear = Vec::new();
                let mut logic_reanchor: Vec<(u32, u32)> = Vec::new();
                let mut logic_clear_subtrees: Vec<u32> = Vec::new();
                let mut drop_trash_backups = Vec::new();
                for ready in awaiting {
                    if let crate::live_edit::ReadyLiveEdit::Reparent {
                        proposal,
                        op,
                        prev_parent,
                        ..
                    } = &ready
                    {
                        led.note_reparent_undo(
                            &proposal.session_pub,
                            op.child_entity_id,
                            *prev_parent,
                            op.new_parent_entity_id,
                        );
                        logic_clear_subtrees.push(op.child_entity_id);
                    }
                    if let crate::live_edit::ReadyLiveEdit::SetField { ops, .. } = &ready {
                        for op in ops {
                            if alchemy_protocol::is_transform_field_id(op.field_id) {
                                scrub_clear.push(op.entity_id);
                                logic_reanchor.push((op.entity_id, op.field_id));
                            }
                        }
                    }
                    if let crate::live_edit::ReadyLiveEdit::Batch { physics_ops, .. } = &ready {
                        for pop in physics_ops {
                            match pop {
                                crate::live_edit::BatchPhysicsOp::SetField(op)
                                    if alchemy_protocol::is_transform_field_id(op.field_id) =>
                                {
                                    scrub_clear.push(op.entity_id);
                                    logic_reanchor.push((op.entity_id, op.field_id));
                                }
                                crate::live_edit::BatchPhysicsOp::Despawn {
                                    entity_id,
                                    to_trash: false,
                                    ..
                                } => {
                                    drop_trash_backups.push(*entity_id);
                                }
                                _ => {}
                            }
                        }
                    }
                    if let crate::live_edit::ReadyLiveEdit::Duplicate { plan, .. } = &ready {
                        let poses: Vec<alchemy_protocol::Entity> = plan
                            .remap
                            .entity_map
                            .iter()
                            .filter_map(|&(_, new_eid)| self.physics.wire_entity_pose(new_eid))
                            .collect();
                        led.confirm_duplicate_barrier(&plan.remap.entity_map, poses);
                    }
                    // SoftLease acquiring actor fixed on Ready (x00f3); not table re-lookup.
                    let unsigned = crate::live_edit::LiveCommitPublisher::make_accept_commit(
                        ready.proposal(),
                        ready.lease_holder_actor_id(),
                    );
                    signed_to_publish.push(led.bump_tip_sign_and_log(unsigned));
                }
                // Release `live_edit` before Zenoh puts and secondary locks (`scrub_overlays`).
                drop(led);
                let pubber = self.require_live_commit();
                for signed in &signed_to_publish {
                    pubber.put_signed_commit(signed);
                }
                for eid in drop_trash_backups {
                    self.physics.drop_trashed_backup(eid);
                    self.physics.clear_logic_base_pose(eid);
                }
                for eid in logic_clear_subtrees {
                    self.physics.clear_logic_base_pose(eid);
                }
                for (eid, field_id) in logic_reanchor {
                    self.physics.reanchor_logic_base_pose(eid, field_id);
                }
                if !scrub_clear.is_empty() {
                    if let Ok(mut overlays) = self.scrub_overlays.lock() {
                        overlays.clear_entities(scrub_clear);
                    }
                }
            }
        } else if !awaiting.is_empty() {
            let awaiting_n = awaiting.len();
            let tip = match self.live_edit.lock() {
                Ok(mut led) => {
                    // LIFO: same-child multi Reparent in one tick must unwind newest first.
                    // Tip stays put and reject is published even if compensating apply fails.
                    let mut rb_fail = 0usize;
                    for ready in awaiting.iter().rev() {
                        match ready {
                            crate::live_edit::ReadyLiveEdit::Duplicate { plan, .. } => {
                                self.physics
                                    .rollback_duplicate_entities(&plan.remap.entity_map);
                            }
                            crate::live_edit::ReadyLiveEdit::SpawnPrefab {
                                plan,
                                registered_world_ids,
                                ..
                            } => {
                                self.physics
                                    .rollback_duplicate_entities(&plan.remap.entity_map);
                                for &eid in registered_world_ids.iter().rev() {
                                    self.spawn_compensate_overlay_async(eid);
                                }
                            }
                            crate::live_edit::ReadyLiveEdit::CreateNode { entity_id, .. } => {
                                self.physics.rollback_created_node(*entity_id);
                            }
                            crate::live_edit::ReadyLiveEdit::RestoreFromTrash {
                                entity_id, ..
                            } => {
                                let _ = self.physics.despawn_entity_to_trash(*entity_id);
                            }
                            crate::live_edit::ReadyLiveEdit::Batch { physics_ops, .. } => {
                                Self::rollback_batch_physics(&mut self.physics, physics_ops);
                            }
                            _ => {}
                        }
                        if !led.rollback_mirrors(ready) {
                            rb_fail += 1;
                        }
                    }
                    if rb_fail > 0 {
                        log::warn!(
                            "live edit barrier-fail rollback: {rb_fail}/{awaiting_n} compensating apply(s) failed; tip unchanged, reject still published"
                        );
                    }
                    led.tip
                }
                Err(_) => {
                    log::error!("LiveEditLedger poisoned on barrier fail; aborting host");
                    std::process::exit(78);
                }
            };
            let pubber = self.require_live_commit();
            for ready in &awaiting {
                pubber.publish_reject(ready.proposal(), alchemy_protocol::edit_reject::APPLY, tip);
            }
            log::warn!(
                "live edit barrier failed; rolled back {awaiting_n} mirror(s) + reject APPLY (tip={tip})"
            );
        }
        self.physics_steps = self.physics_steps.wrapping_add(1);
        self.physics_steps_logged += 1;

        let remove_ids: Vec<u32> = reclaimed.iter().map(|(id, _)| *id).collect();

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
        // x00b1: mvcc + publish_allowed + !catchup → dirty-authored sample (else full scan).
        let mut all_poses = self.outbound.acquire_poses();
        let dirty_authored =
            pub_snap.publish_allowed && !resume_catchup && self.physics.uses_wire_dirty();
        let dirty_inflight_mask = if dirty_authored {
            self.physics
                .fill_wire_dirty_poses(&occupied, slot_count, &mut all_poses)
        } else {
            fill_wire_poses_from_sim(
                &self.physics,
                &occupied,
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

        if self.last_log.elapsed() >= Duration::from_secs(1) {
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
}
