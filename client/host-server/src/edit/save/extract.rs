//! Ledger-to-world Save patch extraction (`save_patches_from_ledger` · s-1104).
//!
//! Guarantees: diffs live ledger against canonical `RoomScene` so empty Save stays idempotent;
//! emits non-CAS `created_nodes` (excluding volatile UI subtrees) and `duplicates` in
//! parent-before-child topological order with sparse metadata (`name`, `active`,
//! `edit_scope_owner_sub`) and forwards referenced standalone `asset_tickets`.
//! Non-guarantees: HTTP transport or world-side CAS.

use super::pose::{
    apply_live_pose_to_entry, collect_volatile_ui_subtree_ids, decode_hex_bytes,
    diff_canonical_pose, is_volatile_avatar_component_kind, live_entry_meta, live_pose_tuple,
    topo_order_entity_ids,
};
use crate::edit::*;

pub(in crate::edit) fn save_patches_from_ledger(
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
    let mut created_nodes = Vec::new();
    let mut duplicates = Vec::new();

    let all_components = led.export_component_records();
    let volatile_ui_ids = collect_volatile_ui_subtree_ids(led, &all_components);

    for pending in led.pending_spawns.values() {
        let eid = pending.entry.entity_id;
        let mut entry = pending.entry.clone();
        if let Some(p) = live_poses.get(&eid) {
            apply_live_pose_to_entry(&mut entry, p);
        }
        let live_parent = led.parent_of(eid);
        if led.is_session_duplicate(live_parent) || led.is_session_created(live_parent) {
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
            meta: live_entry_meta(led, eid),
        });
    }

    let created_ids: Vec<u32> = led
        .session_created_nodes
        .iter()
        .copied()
        .filter(|&eid| led.contains_entity(eid) && !volatile_ui_ids.contains(&eid))
        .collect();
    for eid in topo_order_entity_ids(led, created_ids) {
        let (x, y, z, qx, qy, qz, qw, sx, sy, sz) = live_pose_tuple(live_poses.get(&eid));
        let half_extent = led.half_extent_of(eid).max(0.0);
        let color = led.color_of(eid).unwrap_or([0.85, 0.85, 0.9, 1.0]);
        let flags = led.flags_of(eid).unwrap_or(0);
        let live_parent = led.parent_of(eid);
        let parent_entity_id = if led.is_session_duplicate(live_parent) {
            parents.push(SceneParentPatch {
                entity_id: eid,
                parent_entity_id: live_parent,
            });
            0
        } else {
            live_parent
        };
        let meta = live_entry_meta(led, eid);
        created_nodes.push(crate::room_token::SceneCreatedNodePatch {
            entry: alchemy_protocol::SceneEntry {
                entity_id: eid,
                blake3: String::new(),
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
            name: meta.name,
            active: meta.active,
            edit_scope_owner_sub: meta.edit_scope_owner_sub,
        });
    }

    let dup_ids: Vec<u32> = led
        .session_duplicates
        .keys()
        .copied()
        .filter(|&eid| led.contains_entity(eid) && !volatile_ui_ids.contains(&eid))
        .collect();
    for eid in topo_order_entity_ids(led, dup_ids) {
        let Some(source_entity_id) = led.duplicate_source_of(eid) else {
            continue;
        };
        let src_entry = by_id.get(&source_entity_id).copied();
        let live_pose = live_poses
            .get(&eid)
            .or_else(|| led.duplicate_committed_pose(eid));
        let (x, y, z, qx, qy, qz, qw, sx, sy, sz) = if let Some(p) = live_pose {
            live_pose_tuple(Some(p))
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
            meta: live_entry_meta(led, eid),
        });
    }

    for &eid in led.entity_ids() {
        if led.pending_spawns.contains_key(&eid)
            || led.is_session_duplicate(eid)
            || led.is_session_created(eid)
            || !led.contains_entity(eid)
        {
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
            ..Default::default()
        };
        let mut dirty = false;

        if let Some(live_flags) = led.flags_of(eid) {
            if live_flags != canon.map(|e| e.flags).unwrap_or(0) {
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
                if live_blake3 != canon.map(|e| e.blake3.as_str()).unwrap_or("") {
                    field.blake3 = Some(live_blake3.to_owned());
                    dirty = true;
                }
            }
        }
        if let (Some(c), Some(p)) = (canon, live_poses.get(&eid)) {
            if diff_canonical_pose(&mut field, c, p) {
                dirty = true;
            }
        }
        let live_meta = live_entry_meta(led, eid);
        let default_meta = crate::room_token::SceneEntryMeta::default();
        let canon_meta = scene.entry_meta.get(&eid).unwrap_or(&default_meta);
        if live_meta.name != canon_meta.name {
            field.name = Some(live_meta.name);
            dirty = true;
        }
        if live_meta.active != canon_meta.active {
            field.active = Some(live_meta.active);
            dirty = true;
        }
        if live_meta.edit_scope_owner_sub != canon_meta.edit_scope_owner_sub {
            field.edit_scope_owner_sub = Some(live_meta.edit_scope_owner_sub);
            dirty = true;
        }

        if dirty {
            fields.push(field);
        }
    }

    let mut despawns: Vec<u32> = led.pending_despawns.iter().copied().collect();
    despawns.sort_unstable();

    let live_components: Vec<_> = all_components
        .into_iter()
        .filter(|c| {
            !volatile_ui_ids.contains(&c.owner_entity_id)
                && !is_volatile_avatar_component_kind(c.kind)
        })
        .collect();
    let components = if live_components == scene.components {
        None
    } else {
        Some(live_components)
    };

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
            let expected_prop_key = match alchemy_shared_sim::ComponentKind::from_u16(comp.kind) {
                Some(alchemy_shared_sim::ComponentKind::Texture2D) => {
                    alchemy_protocol::edit_field_id::TEXTURE_2D_ASSET_URI
                }
                Some(alchemy_shared_sim::ComponentKind::AvatarRoot) => {
                    alchemy_protocol::edit_field_id::AVATAR_ASSET_URI
                }
                _ => continue,
            };
            for prop in &comp.props {
                if prop.prop_key != expected_prop_key {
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
        created_nodes,
        duplicates,
        despawns,
        components,
        asset_tickets,
    }
}
