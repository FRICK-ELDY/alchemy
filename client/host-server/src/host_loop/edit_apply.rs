//! SimState cache refresh, overlay resync convergence, and Spawn/Despawn/Batch physics
//! application and rollback helpers for [`super::HostLoop`].
//!
//! Guarantees: failed physics apply rolls back optimistic `LiveEditLedger` mirrors and
//! emits reject `EditCommit` without advancing `tip`; overlay resync converges SceneStore,
//! PhysicsWorld, and shared RoomScene.
//! Non-guarantees: HTTP credential refresh or Zenoh transport.

use std::sync::Arc;

use host_server::room_token::RoomScene;

use crate::inventory_despawn;
use crate::inventory_spawn::enqueue_compensate_overlay_spawn_delete;
use crate::sim::PhysicsWorld;

use super::{HostLoop, ResyncSink, PHYSICS_PER_NET};

impl HostLoop {
    pub(super) fn refresh_sim_state_cache(&self, host_generation: u64) {
        let net_tick = self.physics_steps / PHYSICS_PER_NET;
        // S12: keep the 15Hz physics thread lock-free from `live_edit` and allocation-free
        // from full SceneStore cloning; `spawn_sim_state_queryable` attaches `scene_snapshot`
        // (including `duplicate_origins`) on demand only when a handover query arrives.
        let state = self.physics.export_sim_state(
            &self.room_id,
            host_generation,
            self.manifest_revision,
            self.physics_steps,
            net_tick,
        );
        match self.sim_state_cache.lock() {
            Ok(mut guard) => *guard = Some(state),
            Err(_) => {
                log::error!("sim_state_cache Mutex poisoned; aborting host-server");
                std::process::exit(78);
            }
        }
        match self.dual_ast_cache.lock() {
            Ok(mut guard) => *guard = self.dual_ast.export_runtime_state(),
            Err(_) => {
                log::error!("dual_ast_cache Mutex poisoned; aborting host-server");
                std::process::exit(78);
            }
        }
    }

    /// Production `main` always wires this; missing = miswire → fail-closed abort.
    pub(super) fn require_live_commit(&self) -> &crate::live_edit::LiveCommitPublisher {
        match self.live_commit.as_ref() {
            Some(pubber) => pubber,
            None => {
                log::error!("live_commit publisher missing (miswire); aborting host");
                std::process::exit(78);
            }
        }
    }

    /// HTTP compensate off the physics tick via a single shared worker queue.
    pub(super) fn spawn_compensate_overlay_async(&self, entity_id: u32) {
        enqueue_compensate_overlay_spawn_delete(
            self.world_url.clone(),
            self.room_id.clone(),
            self.http_auth.clone(),
            Arc::clone(&self.shared_scene),
            Arc::clone(&self.live_edit),
            Some(Arc::clone(&self.force_reseal)),
            entity_id,
        );
    }

    /// Apply a re-fetched world scene after a lost overlay despawn (P2-6); bounded re-fetch.
    pub(super) fn handle_overlay_resync(&mut self, entity_id: u32, world: RoomScene, round: u32) {
        let world_revision = world.revision;
        match inventory_despawn::apply_overlay_resync(
            world,
            entity_id,
            &self.shared_scene,
            &self.live_edit,
            &self.force_reseal,
            |id| self.physics.despawn_mesh_entity(id),
        ) {
            Ok(inventory_despawn::ResyncOutcome::Removed { physics_removed }) => {
                let _ = self.overlay_resync.note_reconcile(entity_id);
                log::info!(
                    "despawn resync converged entity_id={entity_id} world_rev={world_revision} physics_removed={physics_removed}"
                );
            }
            Ok(inventory_despawn::ResyncOutcome::StillListed) => {
                log::warn!(
                    "despawn resync entity_id={entity_id}: world rev={world_revision} still lists the entity; keeping live state"
                );
            }
            Ok(inventory_despawn::ResyncOutcome::Superseded) => {
                match inventory_despawn::next_resync_round(round) {
                    Some(next) => self.request_overlay_resync(entity_id, next),
                    None => {
                        // Re-observe under one lock: credential_worker may have advanced
                        // `shared_scene` after `apply_overlay_resync` released its write guard.
                        // If the id is already gone, converge; if still listed, abandon at
                        // *that* revision (single snapshot — same rule as fallback_to_shared_view).
                        let decision = match self.shared_scene.write() {
                            Ok(guard) => {
                                let rev = guard.revision;
                                let listed = guard.entries.iter().any(|e| e.entity_id == entity_id);
                                Some((rev, listed))
                            }
                            Err(_) => None,
                        };
                        match decision {
                            Some((rev, true)) => inventory_despawn::abandon_overlay_resync(
                                entity_id,
                                "shared stayed newer than every fetched generation",
                                rev,
                                &self.overlay_resync,
                            ),
                            Some((_, false)) => {
                                match self.live_edit.lock() {
                                    Ok(mut led) => led.forget_world_absent_entity(entity_id),
                                    Err(_) => {
                                        log::error!("LiveEditLedger poisoned on resync abandon converge; aborting host");
                                        std::process::exit(78);
                                    }
                                }
                                let physics_removed = self.physics.despawn_mesh_entity(entity_id);
                                self.force_reseal
                                    .store(true, std::sync::atomic::Ordering::SeqCst);
                                let _ = self.overlay_resync.note_reconcile(entity_id);
                                log::info!(
                                    "despawn resync rounds exhausted but shared already lacks entity_id={entity_id}; converged physics_removed={physics_removed}"
                                );
                            }
                            None => inventory_despawn::abandon_overlay_resync(
                                entity_id,
                                "shared scene poisoned at abandon",
                                0,
                                &self.overlay_resync,
                            ),
                        }
                    }
                }
            }
            Err(err) => {
                // Only lock poisoning reaches here; every other HostLoop ledger/scene lock is fail-closed.
                log::error!("overlay despawn resync apply failed entity_id={entity_id}: {err:#}; aborting host");
                std::process::exit(78);
            }
        }
    }

    /// Queue a world re-fetch (HTTP off the physics thread); result returns via the despawn inbox.
    pub(super) fn request_overlay_resync(&mut self, entity_id: u32, round: u32) {
        match &mut self.resync_sink {
            ResyncSink::Worker => inventory_despawn::enqueue_overlay_despawn_resync(
                self.world_url.clone(),
                self.room_id.clone(),
                self.http_auth.clone(),
                Arc::clone(&self.shared_scene),
                self.despawn_resync_tx.clone(),
                entity_id,
                round,
                Arc::clone(&self.overlay_resync),
            ),
            #[cfg(test)]
            ResyncSink::Recorded(requests) => requests.push((entity_id, round)),
        }
    }

    pub(super) fn finish_spawn_physics_ok(
        &mut self,
        entry_id: u32,
        entry_flags: u32,
        entry_color: [f32; 4],
        entry_blake3: String,
        blake3: &str,
        edit_proposal: Option<&alchemy_protocol::EditProposal>,
    ) {
        let mut led = match self.live_edit.lock() {
            Ok(g) => g,
            Err(_) => {
                log::error!("LiveEditLedger poisoned after spawn apply Ok; aborting host");
                std::process::exit(78);
            }
        };
        if !led.note_spawn(entry_id, entry_flags, entry_color, entry_blake3) {
            drop(led);
            let _ = self.physics.despawn_mesh_entity(entry_id);
            self.spawn_compensate_overlay_async(entry_id);
            self.reject_spawn_apply(entry_id, edit_proposal);
            log::warn!(
                "spawn rolled back entity_id={} blake3={} (ledger note_spawn failed; reject APPLY if edit)",
                entry_id,
                &blake3[..8.min(blake3.len())]
            );
            return;
        }
        // overlay_entity_ids was set at CAS; a lost-race resync for a previous holder of the same
        // (world-reused) id may have forgotten it in between (P2-6) — restore only in that case.
        led.reassert_overlay_if_forgotten(entry_id);
        let signed_spawn_commit = edit_proposal.map(|proposal| {
            let unsigned = crate::live_edit::LiveCommitPublisher::make_accept_commit(proposal, 0);
            led.bump_tip_sign_and_log(unsigned)
        });
        drop(led);
        if let Some(signed) = signed_spawn_commit {
            self.require_live_commit().put_signed_commit(&signed);
        }
        log::info!(
            "spawn applied entity_id={} blake3={} (xpbd+overlay scene+reseal)",
            entry_id,
            &blake3[..8.min(blake3.len())]
        );
    }

    /// Apply all physics sub-ops of an atomic `ReadyLiveEdit::Batch` (S13).
    ///
    /// On any error, unwinds all already-applied physics mutations in reverse order and restores
    /// pending live queues to the pre-batch checkpoint so earlier accepted ops remain intact.
    pub(super) fn apply_batch_physics(
        physics: &mut PhysicsWorld,
        ops: &[crate::live_edit::BatchPhysicsOp],
    ) -> Result<(), &'static str> {
        let checkpoint = physics.capture_live_pending_checkpoint();
        for (applied, op) in ops.iter().enumerate() {
            let res = match op {
                crate::live_edit::BatchPhysicsOp::Reparent(r) => {
                    physics.queue_live_reparent(r.child_entity_id, r.new_parent_entity_id)
                }
                crate::live_edit::BatchPhysicsOp::SetField(f) => {
                    physics.queue_live_set_field_ops(std::slice::from_ref(f))
                }
                crate::live_edit::BatchPhysicsOp::CreateNode {
                    entity_id,
                    parent_entity_id,
                    pose,
                    flags,
                    half_extent,
                    primitive_kind,
                } => physics.spawn_created_node(
                    *entity_id,
                    *parent_entity_id,
                    *pose,
                    *flags,
                    *half_extent,
                    *primitive_kind,
                ),
                crate::live_edit::BatchPhysicsOp::Despawn { entity_id, .. } => {
                    if physics.despawn_entity_to_trash(*entity_id) {
                        Ok(())
                    } else {
                        Err("batch despawn missing in physics")
                    }
                }
            };
            if let Err(err) = res {
                physics.restore_live_pending_checkpoint(checkpoint);
                Self::rollback_batch_physics(physics, &ops[..applied]);
                return Err(err);
            }
        }
        Ok(())
    }

    /// Compensating reverse rollback for immediate physics mutations (`CreateNode`/`Despawn`)
    /// performed by a `ReadyLiveEdit::Batch` (S13). Deferred pending queues (`Reparent`/`SetField`)
    /// are unwound by `restore_live_pending_checkpoint` (queue fail) or `abandon_live_pending`
    /// (barrier fail).
    pub(super) fn rollback_batch_physics(
        physics: &mut PhysicsWorld,
        ops: &[crate::live_edit::BatchPhysicsOp],
    ) {
        for op in ops.iter().rev() {
            match op {
                crate::live_edit::BatchPhysicsOp::CreateNode { entity_id, .. } => {
                    physics.rollback_created_node(*entity_id);
                }
                crate::live_edit::BatchPhysicsOp::Despawn {
                    entity_id,
                    restore_parent,
                    ..
                } => {
                    let _ = physics.restore_trashed_entity(*entity_id, *restore_parent);
                }
                crate::live_edit::BatchPhysicsOp::Reparent(_)
                | crate::live_edit::BatchPhysicsOp::SetField(_) => {}
            }
        }
    }

    /// Tip Accept + log after sparse despawn already succeeded (canonical sparse-first).
    pub(super) fn finish_despawn_accept(
        &self,
        entity_id: u32,
        physics_ok: bool,
        overlay_removed: bool,
        edit_proposal: Option<&alchemy_protocol::EditProposal>,
    ) {
        if let Some(proposal) = edit_proposal {
            let signed = {
                let mut led = match self.live_edit.lock() {
                    Ok(g) => g,
                    Err(_) => {
                        log::error!("LiveEditLedger poisoned on despawn accept; aborting host");
                        std::process::exit(78);
                    }
                };
                let unsigned =
                    crate::live_edit::LiveCommitPublisher::make_accept_commit(proposal, 0);
                led.bump_tip_sign_and_log(unsigned)
            };
            self.require_live_commit().put_signed_commit(&signed);
        }
        if physics_ok {
            if overlay_removed {
                log::info!("despawn applied entity_id={entity_id} (xpbd+overlay DELETE+reseal)");
            } else {
                log::info!(
                    "despawn applied entity_id={entity_id} (xpbd hide; canonical pending Save)"
                );
            }
        } else {
            log::warn!("despawn entity_id={entity_id} ledger ok but xpbd miss");
        }
    }

    pub(super) fn finish_despawn_apply(
        &mut self,
        entity_id: u32,
        physics_ok: bool,
        overlay_removed: bool,
        edit_proposal: Option<&alchemy_protocol::EditProposal>,
        compensate_entry: Option<&alchemy_protocol::SceneEntry>,
        despawn_author: Option<&crate::live_edit::LogicAuthor>,
    ) {
        let mut led = match self.live_edit.lock() {
            Ok(g) => g,
            Err(_) => {
                log::error!("LiveEditLedger poisoned after despawn apply Ok; aborting host");
                std::process::exit(78);
            }
        };
        let author_root =
            despawn_author.and_then(|_| crate::edit::despawn_logic_author_root(&led, entity_id));
        let despawn_out = if overlay_removed {
            led.note_live_despawn_overlay_deleted(entity_id)
        } else {
            led.note_live_despawn(entity_id)
        };
        match despawn_out {
            crate::live_edit::NoteLiveDespawn::Trashed { .. }
            | crate::live_edit::NoteLiveDespawn::SessionRecycled => {
                if let (Some(root), Some(author)) = (author_root, despawn_author) {
                    led.set_logic_author(root, author.editor_sub.clone(), author.is_privileged);
                }
                let signed_despawn_commit = edit_proposal.map(|proposal| {
                    let unsigned =
                        crate::live_edit::LiveCommitPublisher::make_accept_commit(proposal, 0);
                    led.bump_tip_sign_and_log(unsigned)
                });
                drop(led);
                if let Some(signed) = signed_despawn_commit {
                    self.require_live_commit().put_signed_commit(&signed);
                }
                if physics_ok {
                    if overlay_removed {
                        log::info!(
                            "despawn applied entity_id={entity_id} (xpbd+overlay DELETE+reseal)"
                        );
                    } else {
                        log::info!(
                            "despawn applied entity_id={entity_id} (xpbd hide; canonical pending Save)"
                        );
                    }
                } else {
                    log::warn!("despawn entity_id={entity_id} ledger ok but xpbd miss");
                }
            }
            crate::live_edit::NoteLiveDespawn::Failed => {
                // x0110 overlay path: tip reject + restore XPBD from prepare snapshot
                // (shared may already lack the row after overlay DELETE / install).
                let sparse_live = led.contains_entity(entity_id);
                let needs_restore =
                    crate::live_edit::LiveEditLedger::despawn_failed_needs_physics_restore(
                        physics_ok,
                        sparse_live,
                    );
                drop(led);
                if needs_restore {
                    match compensate_entry {
                        Some(entry) => {
                            if self.physics.spawn_mesh_entry(entry) {
                                log::warn!(
                                    "despawn Failed: restored XPBD mesh entity_id={entity_id} (sparse still live)"
                                );
                            } else {
                                log::error!(
                                    "despawn Failed: XPBD restore refused entity_id={entity_id}; existence may skew"
                                );
                            }
                        }
                        None => {
                            log::error!(
                                "despawn Failed: sparse live but no compensate SceneEntry entity_id={entity_id}; cannot restore XPBD"
                            );
                        }
                    }
                }
                self.reject_edit_apply(edit_proposal);
                log::error!(
                    "despawn apply ok but live_edit trash failed entity_id={entity_id}; reject APPLY"
                );
            }
        }
    }

    /// Spawn apply failed: reject edit Commit if this was `…/edit` (tip unchanged).
    pub(super) fn reject_spawn_apply(
        &self,
        entity_id: u32,
        proposal: Option<&alchemy_protocol::EditProposal>,
    ) {
        let tip = match self.live_edit.lock() {
            Ok(mut led) => {
                // No-op when entity was world-allocated (overlay CAS); keeps freelist tidy if reserved.
                led.release_reserved(entity_id);
                led.tip
            }
            Err(_) => {
                log::error!("LiveEditLedger poisoned on spawn reject; aborting host");
                std::process::exit(78);
            }
        };
        if let Some(proposal) = proposal {
            self.require_live_commit().publish_reject(
                proposal,
                alchemy_protocol::edit_reject::APPLY,
                tip,
            );
        }
    }

    /// Despawn apply failed: reject edit Commit if this was `…/edit` (tip unchanged).
    pub(super) fn reject_edit_apply(&self, proposal: Option<&alchemy_protocol::EditProposal>) {
        let tip = match self.live_edit.lock() {
            Ok(led) => led.tip,
            Err(_) => {
                log::error!("LiveEditLedger poisoned on edit reject; aborting host");
                std::process::exit(78);
            }
        };
        if let Some(proposal) = proposal {
            self.require_live_commit().publish_reject(
                proposal,
                alchemy_protocol::edit_reject::APPLY,
                tip,
            );
        }
    }
}
