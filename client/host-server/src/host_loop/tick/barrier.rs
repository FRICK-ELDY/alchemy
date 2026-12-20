//! Post-`step_dt` live-edit barrier commit and LIFO rollback handling.

use super::super::HostLoop;

impl HostLoop {
    pub(super) fn finish_live_edit_barrier(&mut self, barrier_ok: bool) {
        let awaiting = std::mem::take(&mut self.live_awaiting_barrier);
        if awaiting.is_empty() {
            return;
        }
        if barrier_ok {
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
        } else {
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
    }
}
