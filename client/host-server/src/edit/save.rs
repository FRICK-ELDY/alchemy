//! Save operation (`apply_save`) and ledger-to-world patch extraction (`save_patches_from_ledger`).
//!
//! Guarantees: collects live poses + pending spawns/duplicates/despawns/parents/fields/components
//! into a packed-CAS world Save, installs newer canonical scene, and triggers `force_reseal`.
//! Non-guarantees: HTTP writer authorization (enforced by world-server and upstream control gate).

use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_save(
    proposal: &EditProposal,
    room_id: &str,
    world_url: &str,
    token: &str,
    pop_key: &SigningKey,
    shared_scene: &Arc<RwLock<RoomScene>>,
    live_edit: &SharedLiveEdit,
    force_reseal: &AtomicBool,
    snapshot_cache: &Arc<Mutex<alchemy_protocol::RenderFrame>>,
) -> Result<(Option<EditCommit>, Option<ReadyEdit>)> {
    let live_poses: std::collections::HashMap<u32, alchemy_protocol::Entity> = snapshot_cache
        .lock()
        .map_err(|_| anyhow!("snapshot_cache Mutex poisoned"))?
        .upserts
        .iter()
        .map(|e| (e.id, *e))
        .collect();
    let (tip, patches, saved_overlays) = {
        let led = live_edit
            .lock()
            .map_err(|_| anyhow!("LiveEditLedger poisoned"))?;
        // S12: refuse Save while an EditDuplicate is still awaiting HostLoop physics barrier
        // so we never persist rolled-back duplicates or stale source poses.
        if led.has_in_flight_duplicates() {
            return Ok((
                Some(reject_commit(proposal, edit_reject::SAVE_CONFLICT, led.tip)),
                None,
            ));
        }
        let scene = shared_scene
            .read()
            .map_err(|_| anyhow!("shared scene RwLock poisoned"))?;
        let overlays: Vec<u32> = led.overlay_entity_ids.iter().copied().collect();
        (
            led.tip,
            save_patches_from_ledger(&led, &scene, &live_poses),
            overlays,
        )
    };
    match save_overlay_to_canonical(world_url, room_id, token, pop_key, shared_scene, &patches) {
        Ok(scene) => {
            // Packed revision may advance while composed entries stay equal (overlay→canon).
            if install_shared_scene_if_newer(shared_scene, scene)? {
                force_reseal.store(true, Ordering::SeqCst);
            }
            if let Ok(mut led) = live_edit.lock() {
                led.clear_save_pending_matching(&patches, &saved_overlays);
            }
            // Live tip is independent of packed world revision (x00b7).
            Ok((Some(accept_commit(proposal, tip)), None))
        }
        Err(SceneSaveError::Forbidden) => Ok((
            Some(reject_commit(proposal, edit_reject::SAVE_FORBIDDEN, tip)),
            None,
        )),
        Err(SceneSaveError::Conflict) => Ok((
            Some(reject_commit(proposal, edit_reject::SAVE_CONFLICT, tip)),
            None,
        )),
        Err(SceneSaveError::ParentCycle) => {
            Ok((Some(reject_commit(proposal, edit_reject::CYCLE, tip)), None))
        }
        Err(SceneSaveError::InvalidEntry) | Err(SceneSaveError::DuplicateBlake3) => Ok((
            Some(reject_commit(proposal, edit_reject::PAYLOAD, tip)),
            None,
        )),
        Err(SceneSaveError::Other(_)) => {
            Ok((Some(reject_commit(proposal, edit_reject::WORLD, tip)), None))
        }
    }
}

/// Diff live ledger against shared scene so empty Save stays idempotent (x00b8 / x00b9 / S12).
/// Overlay CAS spawns are **not** listed in `spawns` (merged via overlay→canonical).
/// Session-local `EditDuplicate` clones are emitted in parent-before-child order under
/// `duplicates` with their canonical `source_entity_id` and latest physics poses.
pub(super) fn save_patches_from_ledger(
    led: &crate::live_edit::LiveEditLedger,
    scene: &RoomScene,
    live_poses: &std::collections::HashMap<u32, alchemy_protocol::Entity>,
) -> SceneSavePatches {
    let mut by_id: std::collections::HashMap<u32, &alchemy_protocol::SceneEntry> =
        std::collections::HashMap::with_capacity(scene.entries.len());
    for e in &scene.entries {
        by_id.insert(e.entity_id, e);
    }

    let mut parents = Vec::new();
    let mut fields = Vec::new();
    let mut spawns = Vec::new();
    let mut duplicates = Vec::new();

    for pending in led.pending_spawns.values() {
        let eid = pending.entry.entity_id;
        let mut entry = pending.entry.clone();
        // S12: reflect latest physics pose/rot/scale on pending spawns (including promoted duplicates).
        if let Some(p) = live_poses.get(&eid) {
            entry.x = p.x;
            entry.y = p.y;
            entry.z = p.z;
            entry.qx = p.qx;
            entry.qy = p.qy;
            entry.qz = p.qz;
            entry.qw = p.qw;
            if p.sx > 0.0 && p.sx.is_finite() {
                entry.sx = p.sx;
            }
            if p.sy > 0.0 && p.sy.is_finite() {
                entry.sy = p.sy;
            }
            if p.sz > 0.0 && p.sz.is_finite() {
                entry.sz = p.sz;
            }
        }
        let live_parent = led.parent_of(eid);
        // `spawns` apply before `duplicates` on world-server; if a pending spawn is
        // parented under a session duplicate, set spawn parent=0 and defer link to `parents`.
        if led.is_session_duplicate(live_parent) {
            entry.parent_entity_id = 0;
            parents.push(SceneParentPatch {
                entity_id: eid,
                parent_entity_id: live_parent,
            });
        } else {
            entry.parent_entity_id = live_parent;
        }
        if let Some(flags) = led.flags_of(eid) {
            entry.flags = flags;
        }
        if let Some(color) = led.color_of(eid) {
            entry.r = color[0];
            entry.g = color[1];
            entry.b = color[2];
            entry.a = color[3];
        }
        if let Some(bytes) = led.blake3_bytes(eid) {
            if let Ok(hex) = std::str::from_utf8(bytes) {
                entry.blake3 = hex.to_owned();
            }
        }
        spawns.push(SceneSpawnPatch {
            entry,
            spawn_ticket: pending.spawn_ticket.clone(),
        });
    }

    // S12: emit live session duplicates in parent-before-child topological order.
    let mut dup_ids: Vec<u32> = led
        .session_duplicates
        .keys()
        .copied()
        .filter(|&eid| led.contains_entity(eid))
        .collect();
    dup_ids.sort_unstable();
    let dup_set: std::collections::HashSet<u32> = dup_ids.iter().copied().collect();
    let mut ordered_dups = Vec::with_capacity(dup_ids.len());
    let mut emitted = std::collections::HashSet::with_capacity(dup_ids.len());
    let mut remaining = dup_ids;
    while !remaining.is_empty() {
        let mut next_remaining = Vec::new();
        let mut progress = false;
        for eid in remaining {
            let parent = led.parent_of(eid);
            if parent == 0 || !dup_set.contains(&parent) || emitted.contains(&parent) {
                emitted.insert(eid);
                ordered_dups.push(eid);
                progress = true;
            } else {
                next_remaining.push(eid);
            }
        }
        if !progress {
            ordered_dups.extend(next_remaining);
            break;
        }
        remaining = next_remaining;
    }

    for eid in ordered_dups {
        let Some(source_entity_id) = led.duplicate_source_of(eid) else {
            continue;
        };
        let src_entry = by_id.get(&source_entity_id).copied();
        let live_pose = live_poses
            .get(&eid)
            .or_else(|| led.duplicate_committed_pose(eid));
        let (x, y, z, qx, qy, qz, qw, sx, sy, sz) = if let Some(p) = live_pose {
            (
                p.x,
                p.y,
                p.z,
                p.qx,
                p.qy,
                p.qz,
                p.qw,
                if p.sx > 0.0 && p.sx.is_finite() {
                    p.sx
                } else {
                    1.0
                },
                if p.sy > 0.0 && p.sy.is_finite() {
                    p.sy
                } else {
                    1.0
                },
                if p.sz > 0.0 && p.sz.is_finite() {
                    p.sz
                } else {
                    1.0
                },
            )
        } else if let Some(s) = src_entry {
            let [qx, qy, qz, qw] = alchemy_protocol::scene_entry_quat_xyzw(s);
            let [sx, sy, sz] = alchemy_protocol::scene_entry_scale(s);
            (s.x, s.y, s.z, qx, qy, qz, qw, sx, sy, sz)
        } else {
            (0.0, 1.5, 2.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0)
        };
        let blake3 = led
            .blake3_bytes(eid)
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(str::to_owned)
            .unwrap_or_default();
        let half_extent = if !blake3.is_empty() {
            0.0
        } else {
            let store_he = led.half_extent_of(eid);
            if store_he > 0.0 {
                store_he
            } else {
                src_entry.map(|s| s.half_extent).unwrap_or(0.0)
            }
        };
        let color = led.color_of(eid).unwrap_or([0.85, 0.85, 0.9, 1.0]);
        let flags = led.flags_of(eid).unwrap_or(0);
        let parent_entity_id = led.parent_of(eid);
        duplicates.push(SceneDuplicatePatch {
            entry: alchemy_protocol::SceneEntry {
                entity_id: eid,
                blake3,
                x,
                y,
                z,
                half_extent,
                flags,
                r: color[0],
                g: color[1],
                b: color[2],
                a: color[3],
                qx,
                qy,
                qz,
                qw,
                sx,
                sy,
                sz,
                parent_entity_id,
            },
            source_entity_id,
        });
    }

    for &eid in led.entity_ids() {
        // Pending spawns, session duplicates, and session-local created nodes are not
        // canonical entries in world-server; emitting update patches for them would fail Save.
        if led.pending_spawns.contains_key(&eid)
            || led.is_session_duplicate(eid)
            || led.is_session_created(eid)
        {
            continue;
        }
        // Trashed rows stay in sparse until GC/Save clear — not live Save diffs
        // (canonical delete is `pending_despawns` / x00e3).
        if !led.contains_entity(eid) {
            continue;
        }
        let canon = by_id.get(&eid);
        let live_parent = led.parent_of(eid);
        let canon_parent = canon.map(|e| e.parent_entity_id).unwrap_or(0);
        if live_parent != canon_parent {
            parents.push(SceneParentPatch {
                entity_id: eid,
                parent_entity_id: live_parent,
            });
        }

        let mut field = SceneFieldPatch {
            entity_id: eid,
            flags: None,
            r: None,
            g: None,
            b: None,
            a: None,
            blake3: None,
        };
        let mut dirty = false;

        if let Some(live_flags) = led.flags_of(eid) {
            let canon_flags = canon.map(|e| e.flags).unwrap_or(0);
            if live_flags != canon_flags {
                field.flags = Some(live_flags);
                dirty = true;
            }
        }
        if let Some(live_color) = led.color_of(eid) {
            let (cr, cg, cb, ca) = match canon {
                Some(e) => (e.r, e.g, e.b, if e.a == 0.0 { 1.0 } else { e.a }),
                None => (0.0, 0.0, 0.0, 1.0),
            };
            if live_color != [cr, cg, cb, ca] {
                field.r = Some(live_color[0]);
                field.g = Some(live_color[1]);
                field.b = Some(live_color[2]);
                field.a = Some(live_color[3]);
                dirty = true;
            }
        }
        if let Some(bytes) = led.blake3_bytes(eid) {
            if let Ok(live_blake3) = std::str::from_utf8(bytes) {
                let canon_blake3 = canon.map(|e| e.blake3.as_str()).unwrap_or("");
                if live_blake3 != canon_blake3 {
                    field.blake3 = Some(live_blake3.to_owned());
                    dirty = true;
                }
            }
        }

        if dirty {
            fields.push(field);
        }
    }

    let mut despawns: Vec<u32> = led.pending_despawns.iter().copied().collect();
    despawns.sort_unstable();

    // S12/S13: include components owned by canonical/overlay/duplicated entities,
    // excluding unsaved session-local created nodes not present in world-server.
    let live_components: Vec<_> = led
        .export_component_records()
        .into_iter()
        .filter(|c| !led.is_session_created(c.owner_entity_id))
        .collect();
    let components = if live_components == scene.components {
        None
    } else {
        Some(live_components)
    };

    // s-1102: forward pending standalone asset tickets (e.g. independent Texture2D PNG blobs)
    // referenced by components in this Save and not already covered by `spawns`.
    let mut asset_tickets = Vec::new();
    if let Some(ref comps) = components {
        let spawn_blake3s: std::collections::HashSet<String> = spawns
            .iter()
            .filter(|s| !s.entry.blake3.is_empty())
            .map(|s| s.entry.blake3.to_ascii_lowercase())
            .collect();
        let mut referenced_blake3s: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        for comp in comps {
            if comp.kind != alchemy_shared_sim::ComponentKind::Texture2D.as_u16() {
                continue;
            }
            for prop in &comp.props {
                if prop.prop_key != alchemy_protocol::edit_field_id::TEXTURE_2D_ASSET_URI {
                    continue;
                }
                if let Some(raw) = decode_hex_bytes(&prop.value_hex) {
                    if let Ok(uri) = std::str::from_utf8(&raw) {
                        if let Ok(alchemy_protocol::AssetUriRef::Blob { blake3_hex, .. }) =
                            alchemy_protocol::parse_asset_uri(uri)
                        {
                            referenced_blake3s.insert(blake3_hex.to_ascii_lowercase());
                        }
                    }
                }
            }
        }
        for blake3 in referenced_blake3s {
            if spawn_blake3s.contains(&blake3) {
                continue;
            }
            if let Some(ticket) = led.pending_asset_tickets.get(&blake3) {
                asset_tickets.push(crate::room_token::SceneAssetTicketPatch {
                    blake3,
                    spawn_ticket: ticket.clone(),
                });
            }
        }
    }

    SceneSavePatches {
        parents,
        fields,
        spawns,
        duplicates,
        despawns,
        components,
        asset_tickets,
    }
}

fn decode_hex_bytes(hex: &str) -> Option<Vec<u8>> {
    let (chunks, rem) = hex.as_bytes().as_chunks::<2>();
    if !rem.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(chunks.len());
    for pair in chunks {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}
