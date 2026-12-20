//! SceneStore mirror reconciliation and Save / Spawn status projection for `EditCommit`.

use alchemy_protocol::EditCommit;

use crate::scene::SharedState;

/// If `commit.op_id` matches a pending Room Save, publish Dash status (x00b7).
///
/// Writes status first, then compare-and-clears `pending_save_op_id` only while it still
/// equals `commit.op_id`. Status lock failure leaves pending set so busy stays (no
/// silent unlock to a stuck `saving…` with pending already cleared).
pub(super) fn note_save_commit(shared: &SharedState, commit: &EditCommit, accepted: bool) {
    let matches = match shared.pending_save_op_id.lock() {
        Ok(g) => *g == Some(commit.op_id),
        Err(_) => return,
    };
    if !matches {
        return;
    }

    let status = if accepted {
        "saved".to_string()
    } else {
        match commit.reject_reason {
            alchemy_protocol::edit_reject::SAVE_FORBIDDEN => {
                "forbidden — active host must be scene writer (owner/editor)".into()
            }
            alchemy_protocol::edit_reject::SAVE_CONFLICT => "conflict — try Save again".into(),
            alchemy_protocol::edit_reject::CYCLE => "cycle — parent loop rejected".into(),
            alchemy_protocol::edit_reject::PAYLOAD => "invalid save patch".into(),
            alchemy_protocol::edit_reject::WORLD => "save failed — try again".into(),
            alchemy_protocol::edit_reject::AUTH => "forbidden — not authorized".into(),
            other => format!("save rejected (reason={other})"),
        }
    };
    let Ok(mut slot) = shared.room_save_status.lock() else {
        return;
    };
    *slot = Some(status);
    drop(slot);

    if let Ok(mut pending) = shared.pending_save_op_id.lock() {
        if *pending == Some(commit.op_id) {
            *pending = None;
        }
    }
}

/// Inventory-facing short status for a Take out / spawn reject reason (#355).
pub(crate) fn spawn_reject_status(reason: u32) -> String {
    match reason {
        alchemy_protocol::edit_reject::AUTH => "spawn forbidden (403)".into(),
        alchemy_protocol::edit_reject::RATE => "spawn rate limited".into(),
        alchemy_protocol::edit_reject::STALE_PRECONDITION => {
            "spawn conflict — scene updated, try again".into()
        }
        alchemy_protocol::edit_reject::WORLD => "spawn rejected by world".into(),
        alchemy_protocol::edit_reject::APPLY => "spawn apply failed — retry".into(),
        alchemy_protocol::edit_reject::PAYLOAD => "invalid spawn payload".into(),
        alchemy_protocol::edit_reject::SIG => "spawn signature rejected".into(),
        other => format!("spawn rejected (reason={other})"),
    }
}

/// If `commit.op_id` is a pending Take out spawn, publish Inventory status (#355).
///
/// Accept with remaining pending → `placed — N pending`; last accept after puts
/// finish → `placed`. While paced puts are still open, never claim final `placed`
/// even if the pending set is momentarily empty.
/// Reject clears that op and surfaces a short reason (other pending may still settle).
pub(super) fn note_spawn_commit(shared: &SharedState, commit: &EditCommit, accepted: bool) {
    let Ok(mut batch) = shared.inventory_spawn_batch.lock() else {
        return;
    };
    if batch.abandoned {
        return;
    }
    if !batch.pending_op_ids.remove(&commit.op_id) {
        return;
    }
    let remaining = batch.pending_op_ids.len();

    if !accepted {
        if !batch.had_reject {
            batch.had_reject = true;
            batch.status = Some(spawn_reject_status(commit.reject_reason));
        }
        return;
    }

    // Keep the first reject visible for the batch (#355).
    if batch.had_reject {
        return;
    }

    batch.status = Some(if remaining == 0 && !batch.puts_active {
        "placed".to_string()
    } else if remaining == 0 {
        "spawn accepted — putting more…".to_string()
    } else {
        format!("placed — {remaining} pending")
    });
}

/// Reconcile a verified `EditCommit` against [`SharedState::scene_store`] and
/// [`SharedState::pending_edits`] (S2).
///
/// - On `accepted == true` and `is_new_rev == true`: applies all sparse ops carried
///   in `commit.ops` (covering both local and remote peers in one clone-on-write
///   generation) and publishes the new generation **before** removing `commit.op_id`
///   from `pending_edits` (zero visibility gap / flicker).
/// - On `accepted == true` and `is_new_rev == false` (duplicate / stale redelivery):
///   skips mutating `scene_store` so stale commits cannot rewind newer state, and
///   still clears `commit.op_id` from `pending_edits`.
/// - On `accepted == false`: drops `commit.op_id` from `pending_edits` so UI and
///   rendering automatically roll back to the confirmed `SceneStore` generation.
pub(crate) fn apply_edit_commit_to_mirror(
    scene_store: &alchemy_shared_sim::SceneStoreSnapshot,
    pending_edits: &std::sync::Mutex<alchemy_client_core::pending_edits::PendingEditOverlay>,
    commit: &EditCommit,
    is_new_rev: bool,
) -> bool {
    use alchemy_protocol::edit_op::Op;
    use alchemy_shared_sim::{lookup_field_spec, CrdtOp, OpTimestamp};

    if !commit.accepted {
        pending_edits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(commit.op_id);
        return false;
    }

    let mut applied = false;
    if is_new_rev && !commit.ops.is_empty() {
        scene_store.update_if_changed(|store| {
            let mut changed = false;
            for edit_op in &commit.ops {
                let Some(ref op) = edit_op.op else {
                    continue;
                };
                let ts = OpTimestamp::new(store.max_lamport().saturating_add(1), 0);
                match op {
                    Op::SetField(f) => {
                        let Some(spec) = lookup_field_spec(f.field_id) else {
                            continue;
                        };
                        let Some(value) = spec.decode_and_validate(&f.value) else {
                            continue;
                        };
                        let crdt_op = if f.component_id > 0 {
                            CrdtOp::SetComponentProperty {
                                ts,
                                component_id: f.component_id,
                                prop_key: f.field_id,
                                value,
                            }
                        } else {
                            CrdtOp::SetProperty {
                                ts,
                                node: f.entity_id,
                                prop_key: f.field_id,
                                value,
                            }
                        };
                        if store.apply_sparse(crdt_op).is_success() {
                            changed = true;
                        }
                    }
                    Op::Reparent(r) => {
                        let new_parent =
                            (r.new_parent_entity_id != 0).then_some(r.new_parent_entity_id);
                        if store
                            .apply_sparse(CrdtOp::MoveNode {
                                ts,
                                node: r.child_entity_id,
                                new_parent,
                            })
                            .is_success()
                        {
                            changed = true;
                        }
                    }
                    Op::Despawn(d) => {
                        // Mirror host LiveEditLedger::note_despawn: evacuate direct children
                        // before moving to TRASH_ENTITY_ID so parent links stay aligned.
                        if store.move_to_trash_sparse(d.entity_id, ts).is_ok() {
                            changed = true;
                        }
                    }
                    Op::AttachComponent(a) => {
                        if let Ok(kind_u16) = u16::try_from(a.component_kind) {
                            if let Some(kind) =
                                alchemy_shared_sim::ComponentKind::from_u16(kind_u16)
                            {
                                if store
                                    .apply_sparse(CrdtOp::AttachComponent {
                                        ts,
                                        component_id: a.component_id,
                                        owner: a.entity_id,
                                        kind,
                                    })
                                    .is_success()
                                {
                                    changed = true;
                                }
                            }
                        }
                    }
                    Op::DetachComponent(d) => {
                        if store
                            .apply_sparse(CrdtOp::DetachComponent {
                                ts,
                                component_id: d.component_id,
                            })
                            .is_success()
                        {
                            changed = true;
                        }
                    }
                    Op::SetComponentEnabled(e) => {
                        if store
                            .apply_sparse(CrdtOp::SetComponentEnabled {
                                ts,
                                component_id: e.component_id,
                                enabled: e.enabled,
                            })
                            .is_success()
                        {
                            changed = true;
                        }
                    }
                    Op::Duplicate(d) => {
                        let entity_map: Vec<(u32, u32)> = d
                            .entity_remap
                            .iter()
                            .map(|m| (m.old_entity_id, m.new_entity_id))
                            .collect();
                        let component_map: Vec<(u64, u64)> = d
                            .component_remap
                            .iter()
                            .map(|m| (m.old_component_id, m.new_component_id))
                            .collect();
                        if let Some(prefab) =
                            alchemy_shared_sim::export_subtree_prefab(store, d.source_entity_id)
                        {
                            if let Some(plan) = alchemy_shared_sim::remap_subtree_with_fixed_map(
                                &prefab,
                                None,
                                &entity_map,
                                &component_map,
                                alchemy_shared_sim::ExternalRefPolicy::Keep,
                                ts,
                            ) {
                                if alchemy_shared_sim::apply_duplicate_plan_sparse(store, &plan) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    Op::CreateNode(c) => {
                        if c.new_entity_id != 0 {
                            let parent = (c.parent_entity_id != 0).then_some(c.parent_entity_id);
                            if store
                                .apply_sparse(CrdtOp::SpawnNode {
                                    ts,
                                    node: c.new_entity_id,
                                    parent,
                                })
                                .is_success()
                            {
                                changed = true;
                                let _ = store.apply_sparse(CrdtOp::SetProperty {
                                    ts,
                                    node: c.new_entity_id,
                                    prop_key: alchemy_protocol::edit_field_id::FLAGS,
                                    value: alchemy_shared_sim::PropValue::U32(c.flags),
                                });
                                let (pk_key, pk_val) =
                                    alchemy_shared_sim::legacy_compat::legacy_primitive_kind_prop(
                                        c.primitive_kind,
                                    );
                                let _ = store.apply_sparse(CrdtOp::SetProperty {
                                    ts,
                                    node: c.new_entity_id,
                                    prop_key: pk_key,
                                    value: pk_val,
                                });
                                let _ = store.apply_sparse(CrdtOp::SetProperty {
                                    ts,
                                    node: c.new_entity_id,
                                    prop_key: alchemy_protocol::edit_field_id::NODE_ACTIVE,
                                    value: alchemy_shared_sim::PropValue::Bool(true),
                                });
                                if let Some((he_key, he_val)) =
                                    alchemy_shared_sim::legacy_compat::legacy_half_extent_prop(
                                        c.half_extent,
                                    )
                                {
                                    let _ = store.apply_sparse(CrdtOp::SetProperty {
                                        ts,
                                        node: c.new_entity_id,
                                        prop_key: he_key,
                                        value: he_val,
                                    });
                                }
                                if !c.name.is_empty() {
                                    let _ = store.apply_sparse(CrdtOp::SetProperty {
                                        ts,
                                        node: c.new_entity_id,
                                        prop_key: alchemy_protocol::edit_field_id::NODE_NAME,
                                        value: alchemy_shared_sim::PropValue::Bytes(
                                            c.name.as_bytes().to_vec(),
                                        ),
                                    });
                                }
                            }
                        }
                    }
                    Op::RestoreFromTrash(r) => {
                        let parent =
                            (r.restore_parent_entity_id != 0).then_some(r.restore_parent_entity_id);
                        if store
                            .restore_from_trash_sparse(r.entity_id, parent, ts)
                            .is_success()
                        {
                            changed = true;
                        }
                    }
                    Op::SpawnPrefab(p) => {
                        let entity_map: Vec<(u32, u32)> = p
                            .entity_remap
                            .iter()
                            .map(|m| (m.old_entity_id, m.new_entity_id))
                            .collect();
                        let component_map: Vec<(u64, u64)> = p
                            .component_remap
                            .iter()
                            .map(|m| (m.old_component_id, m.new_component_id))
                            .collect();
                        if let Some(doc) =
                            alchemy_shared_sim::subtree_prefab_from_edit_spawn_prefab(p)
                        {
                            let new_root_parent =
                                (p.parent_entity_id != 0).then_some(p.parent_entity_id);
                            if let Some(plan) = alchemy_shared_sim::remap_subtree_with_fixed_map(
                                &doc.prefab,
                                Some(new_root_parent),
                                &entity_map,
                                &component_map,
                                alchemy_shared_sim::ExternalRefPolicy::Clear,
                                ts,
                            ) {
                                if alchemy_shared_sim::apply_duplicate_plan_sparse(store, &plan) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    // Spawned entities arrive via host Manifest refresh (`seed_scene_store_from_manifest`);
                    // EditSpawn does not carry the host-assigned entity_id.
                    Op::Spawn(_) | Op::Save(_) => {}
                }
            }
            applied = changed;
            changed
        });
    }

    pending_edits
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(commit.op_id);
    applied
}
