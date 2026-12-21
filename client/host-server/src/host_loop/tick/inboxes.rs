//! Spawn, despawn, and live-edit inbox draining at the start of each physics tick.

use crate::inventory_despawn;
use crate::inventory_spawn;

use super::super::HostLoop;

impl HostLoop {
    pub(super) fn drain_spawn_inbox(&mut self) {
        let Some(ready) = self.spawn_inbox.try_recv() else {
            return;
        };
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

    pub(super) fn drain_despawn_inbox(&mut self) {
        let Some(ready) = self.despawn_inbox.try_recv() else {
            return;
        };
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
        let Some(ready) = ready else {
            return;
        };
        let entity_id = ready.entity_id;
        let edit_proposal = ready.edit_proposal.clone();
        let despawn_author = ready.despawn_author.clone();
        match &ready.prepare {
            // x0110: sparse-first (Reparent 同型). Failed → tip reject、XPBD 未着手で
            // SceneStore ↔ EpochSheet 存在集合が一致したまま。
            inventory_despawn::DespawnPrepare::CanonicalHide => {
                let despawn_out = match self.live_edit.lock() {
                    Ok(mut led) => {
                        let author_root = despawn_author
                            .as_ref()
                            .and_then(|_| crate::edit::despawn_logic_author_root(&led, entity_id));
                        let out = led.note_live_despawn(entity_id);
                        if !matches!(out, crate::live_edit::NoteLiveDespawn::Failed) {
                            if let (Some(root), Some(author)) =
                                (author_root, despawn_author.as_ref())
                            {
                                led.set_logic_author(
                                    root,
                                    author.editor_sub.clone(),
                                    author.is_privileged,
                                );
                            }
                        }
                        out
                    }
                    Err(_) => {
                        log::error!("LiveEditLedger poisoned on canonical despawn; aborting host");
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
                log::error!("despawn Resync reached the borrowed arm entity_id={entity_id}");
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
                            despawn_author.as_ref(),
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
                                despawn_author.as_ref(),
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

    /// Drain live Ready edits into `FrameBridge`. Returns whether procedural box projection
    /// must resync this tick (s-728).
    pub(super) fn drain_live_edit_inbox(&mut self) -> bool {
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
        procedural_box_resync
    }
}
