//! Presence reclaim, Grab ↔ SoftLease arbitration, and Ring 1 → Ring 2 SimPatch sync.

use crate::presence::{lock_or_fatal, PoseOverride};

use super::super::HostLoop;

impl HostLoop {
    pub(super) fn reclaim_presence_slots(&mut self, reclaimed: &[(u32, String)]) {
        for (entity_id, sub) in reclaimed {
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
    }

    pub(super) fn apply_presence_intents_and_grabs(
        &mut self,
        occupied: &[Option<String>],
        by_slot: &[PoseOverride],
        slot_count: usize,
    ) {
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
    }

    pub(super) fn sync_sim_patches_and_projection(&mut self, procedural_box_resync: bool) {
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
    }
}
