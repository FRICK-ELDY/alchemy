//! Accepted SceneManifest application: entity pose seeding, render defs, snapshot, and mesh remount.

use std::collections::HashSet;
use std::sync::mpsc;

use alchemy_protocol::{scene_entry_quat_xyzw, scene_entry_scale, SceneEntry, SceneManifest};
use alchemy_shared_sim::{scene_entry_color_rgba, ManifestIndex};

use crate::bus::frame::fetch_snapshot;
use crate::scene::{EntityPose, MeshRemountJob, SharedState, WorldView};

/// Enqueue remount jobs for distinct legacy Manifest blake3s not yet in `last_sent` (#354 / s-814).
///
/// `StaticMesh` URIs are enqueued exclusively via `SharedState::enqueue_static_mesh_remounts_from_store`
/// (single source of truth; avoids double-submission and respects sticky failure semantics).
/// No-mesh `ClearMeshes` is sent once only when **both** legacy `scene_meshes` and component
/// `StaticMesh` references (`has_static_meshes`) are absent.
pub(super) fn enqueue_mesh_remount_jobs(
    blake3_tx: &mpsc::SyncSender<MeshRemountJob>,
    scene_meshes: &[(u32, String)],
    has_static_meshes: bool,
    last_sent_blake3s: &mut HashSet<String>,
) {
    let mut distinct_legacy = Vec::new();
    let mut seen_legacy = HashSet::new();
    for (_, blake3) in scene_meshes {
        if seen_legacy.insert(blake3.clone()) {
            distinct_legacy.push(blake3.clone());
        }
    }
    if distinct_legacy.is_empty() && !has_static_meshes {
        // Notify remount once while in no-mesh state. Clear prior hexes so a later
        // Manifest that reintroduces the same blake3 is not suppressed after remounted
        // was cleared on the ClearMeshes path (#354).
        if last_sent_blake3s.len() == 1 && last_sent_blake3s.contains("") {
            return;
        }
        match blake3_tx.try_send(MeshRemountJob::ClearMeshes(
            "SceneManifest has no mesh entity blake3".to_string(),
        )) {
            Ok(()) => {
                last_sent_blake3s.clear();
                last_sent_blake3s.insert(String::new());
            }
            Err(err) => {
                log::warn!("Manifest mesh blake3 remount channel full/closed: {err}");
            }
        }
        return;
    }
    // Drop the no-mesh sentinel and hexes no longer in the Manifest so removed
    // blake3s can be re-fetched if they return later (paired with pending prune).
    let distinct_set: HashSet<String> = distinct_legacy.iter().cloned().collect();
    last_sent_blake3s.retain(|h| distinct_set.contains(h));
    for hex in distinct_legacy {
        if last_sent_blake3s.contains(&hex) {
            continue;
        }
        // Update last_sent only after try_send succeeds so Full/Disconnected
        // does not permanently suppress remount for this hex (x007d / #354).
        match blake3_tx.try_send(MeshRemountJob::LegacyBlake3(hex.clone())) {
            Ok(()) => {
                last_sent_blake3s.insert(hex);
            }
            Err(err) => {
                log::warn!("Manifest mesh blake3 remount channel full/closed: {err}");
                // Stop early; remaining hexes retry on a later Manifest put.
                break;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_accepted_manifest(
    session: &zenoh::Session,
    shared: &SharedState,
    blake3_tx: &mpsc::SyncSender<MeshRemountJob>,
    manifest: &SceneManifest,
    accepted_seal: Option<String>,
    generation_changed: bool,
    last_sent_blake3s: &mut HashSet<String>,
    snapshot_ok: &mut bool,
) {
    if generation_changed {
        log::info!(
            "SceneManifest host_generation advanced to {}; reset world + renew Intent session",
            manifest.host_generation
        );
        shared.reset_for_host_generation();
        *snapshot_ok = false;
        last_sent_blake3s.clear();
    }
    // Accepted Manifest only — PlaceRead needs this seal (x006c).
    // After generation reset (clears seal), re-apply the accepted seal.
    if let Ok(mut slot) = shared.last_world_seal.lock() {
        *slot = accepted_seal;
    }
    // Classification: ManifestIndex (shared-sim / x0030; priority = x0027).
    // x003c: send mesh blake3 BEFORE snapshot GET — boot wait must not
    // depend on snapshot latency (auth path bails on Manifest timeout).
    let index = ManifestIndex::from_entries(&manifest.entries);
    let mesh_id = index.mesh_entity_id.unwrap_or(0);
    if let Some(mid) = index.mesh_entity_id {
        if let Some(entry) = manifest.entries.iter().find(|e| e.entity_id == mid) {
            if entry.half_extent > 0.0 {
                log::warn!(
                    "scene entry {} has blake3 + half_extent; mesh wins (box ignored)",
                    entry.entity_id
                );
            }
        }
    }
    // x006e put-back list: 64 ascii-hex blake3 only (CAS key).
    // shared-sim treats any non-empty blake3 as Mesh; short/non-hex
    // hashes may still draw but are intentionally omitted here.
    // #354: also the remount download set (distinct blake3s enqueued below).
    let scene_meshes: Vec<(u32, String)> = manifest
        .entries
        .iter()
        .filter(|e| {
            !alchemy_protocol::scene_entry_is_user_root(e.entity_id)
                && e.blake3.len() == 64
                && e.blake3.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .map(|e| (e.entity_id, e.blake3.clone()))
        .collect();
    {
        if let Some(mut world) = shared.world.try_write() {
            // `generation_changed` forces Vacant seed even if a Frame Applied during the unlocked
            // Intent window inside `reset_for_host_generation` (last_frame_tick may already be Some).
            apply_manifest_entity_poses(&mut world, &manifest.entries, generation_changed);
        } else {
            log::warn!("skip Manifest pose seed: world writer poisoned");
        }
    }
    shared.seed_scene_store_from_manifest(&manifest.entries);
    // S12: apply Manifest fallback defs merged atomically with live SceneStore definitions
    // so unsaved duplicates never flicker and trashed entities never momentarily reappear.
    shared.apply_manifest_and_sync_render_defs(
        index.grabbable,
        index.half_extents,
        scene_meshes,
        mesh_id,
    );
    if !*snapshot_ok {
        if let Some(cap) = shared.wire_cap() {
            *snapshot_ok = fetch_snapshot(session, shared.get_room_id().as_ref(), &cap, shared);
        }
    }
    // S12 / s-814: read effective meshes (legacy SceneEntry.blake3 + StaticMesh components)
    // after initial `fetch_snapshot` so Late Join RoomSnapshot meshes enqueue downloads
    // immediately instead of waiting for the next Manifest republish.
    let effective_meshes = shared.scene_meshes();
    let static_meshes = shared.static_mesh_remount_entries();
    let mut keep: HashSet<String> = effective_meshes.iter().map(|(_, b)| b.clone()).collect();
    for (b, _) in &static_meshes {
        keep.insert(b.clone());
    }
    shared.prune_pending_world_meshes(&keep);
    enqueue_mesh_remount_jobs(
        blake3_tx,
        &effective_meshes,
        !static_meshes.is_empty(),
        last_sent_blake3s,
    );
    log::info!(
        "SceneManifest generation={} revision={} entries={} pin_ok attested snapshot_ok={}",
        manifest.host_generation,
        manifest.revision,
        manifest.entries.len(),
        *snapshot_ok
    );
}

/// Apply Manifest entry TRS / tint into `world.entities` (x002c / #356).
///
/// Vacant seed uses author TRS when:
/// - Frame/snapshot pose authority is absent (`last_frame_tick` is `None` — cold join), or
/// - `force_vacant_trs_seed` (the Accept that advanced `host_generation`), so a Frame that
///   Applied during `reset_for_host_generation`'s unlocked Intent window cannot suppress
///   bootstrap for ids not yet in the Frame.
///
/// Otherwise Vacant ids stay empty: AOI prune intentionally removed them, and Interest
/// enter / snapshot reintroduce live poses — not author TRS ghosts (#356).
pub(super) fn apply_manifest_entity_poses(
    world: &mut WorldView,
    entries: &[SceneEntry],
    force_vacant_trs_seed: bool,
) {
    let seed_vacant = force_vacant_trs_seed || world.last_frame_tick.is_none();
    for entry in entries {
        let (r, g, b, a) = scene_entry_color_rgba(entry);
        match world.entities.entry(entry.entity_id) {
            std::collections::hash_map::Entry::Vacant(v) => {
                if !seed_vacant {
                    continue;
                }
                let [qx, qy, qz, qw] = scene_entry_quat_xyzw(entry);
                let [sx, sy, sz] = scene_entry_scale(entry);
                v.insert(EntityPose {
                    x: entry.x as f32,
                    y: entry.y as f32,
                    z: entry.z as f32,
                    qx: qx as f32,
                    qy: qy as f32,
                    qz: qz as f32,
                    qw: qw as f32,
                    sx: sx as f32,
                    sy: sy as f32,
                    sz: sz as f32,
                    r,
                    g,
                    b,
                    a,
                });
            }
            std::collections::hash_map::Entry::Occupied(mut o) => {
                // Frame owns pose (quat/scale); Manifest revises tint only
                // — no TRS reseed on revision (x002c).
                if entry.a > 0.0 {
                    let p = o.get_mut();
                    p.r = r;
                    p.g = g;
                    p.b = b;
                    p.a = a;
                }
            }
        }
    }
}
