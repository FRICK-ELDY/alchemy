//! Generation-gated mesh remount worker for Manifest blake3 / StaticMesh Asset URI jobs.

use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::thread;

use anyhow::{Context, Result};

use crate::api::assets_fetch::{
    asset_uri_authority_allowed, load_auth_mesh_checked, load_auth_mesh_for_asset_uri_checked,
    try_place_read_for_mesh, AuthMeshLoad,
};
use crate::mesh::placeholder_error_mesh;
use crate::scene::{AssetStatusUpdate, MeshRemountJob, RemountedBlake3Update, SharedState};

use super::bus::ensure_room_bus;

/// Spawn remount worker + room bus with `Some(blake3_tx)` (x007d / s-814).
/// Worker is started only when the bus actually starts (`Ok(true)`).
pub(super) fn start_room_bus_with_remount(
    shared: &Arc<SharedState>,
    session: &zenoh::Session,
) -> Result<bool> {
    // Capacity ≥ MESH_DRAW_SLOTS so a multi-GLB Manifest / StaticMesh scene can enqueue distinct jobs (#354).
    let (blake3_tx, blake3_rx) =
        mpsc::sync_channel::<MeshRemountJob>(crate::scene::MESH_DRAW_SLOTS);
    let live_tx = blake3_tx.clone();
    let started = ensure_room_bus(shared, session, Some(blake3_tx))?;
    if started {
        let shared_worker = Arc::clone(shared);
        // If spawn fails after bus start, Manifest still holds `blake3_tx` with no consumer
        // until Leave `close_zenoh` / `room_bus_started` clear + bind retry recreates the bus.
        // Err propagates so bind does not pretend remount is live.
        thread::Builder::new()
            .name("mesh-remount".into())
            .spawn(move || mesh_remount_loop(shared_worker, blake3_rx))
            .context("spawn mesh-remount")?;
        shared.set_mesh_remount_tx(Some(live_tx));
        let tex_tx = super::texture_fetch::spawn_texture_fetch_worker(shared)?;
        shared.set_texture_fetch_tx(Some(tex_tx));
    }
    Ok(started)
}

/// Apply an `AuthMeshLoad` outcome into `SharedState` under `job_gen`.
fn apply_mesh_remount_outcome(
    shared: &SharedState,
    hex: &str,
    job_gen: u64,
    outcome: AuthMeshLoad,
) {
    match outcome {
        AuthMeshLoad::Ready(mesh) => {
            let verts = mesh.positions.len();
            if shared.try_apply_world_remount(
                hex.to_string(),
                mesh,
                job_gen,
                RemountedBlake3Update::Insert(hex.to_string()),
                AssetStatusUpdate::Clear,
            ) {
                log::info!(
                    "mesh remount ready: blake3={} verts={}",
                    &hex[..8.min(hex.len())],
                    verts
                );
            } else {
                log::info!(
                    "mesh remount discard: generation/wire_cap changed during GET blake3={}",
                    &hex[..8.min(hex.len())]
                );
            }
        }
        AuthMeshLoad::Placeholder { mesh, status } => {
            // Do not insert remounted — Manifest will not re-send this hex;
            // recovery is Leave / re-Join (documented non-guarantee).
            // Upsert under this blake3 only so other GLBs stay (#354).
            if !shared.try_apply_world_remount(
                hex.to_string(),
                mesh,
                job_gen,
                RemountedBlake3Update::Unchanged,
                AssetStatusUpdate::Set(status),
            ) {
                log::info!(
                    "mesh remount discard: stale after placeholder GET blake3={}",
                    &hex[..8.min(hex.len())]
                );
            }
        }
    }
}

/// Manifest blake3 / StaticMesh URI → authority gate + PlaceRead + assets GET →
/// [`SharedState::try_apply_world_remount`] upsert (x007d / #354 / s-814).
///
/// Snapshot [`SharedState::remount_generation`] when a job starts; apply mesh + remounted/status
/// only through the generation-gated helper (atomic vs Leave / host-generation).
/// Placeholder / missing access-token paths do **not** insert into the remounted set; Manifest
/// skips re-sending hexes already in `last_sent` — GET failure for that blake3 stays sticky
/// until Leave / re-Join (x007d non-guarantee). Failed upserts still key that blake3 only (#354).
fn mesh_remount_loop(shared: Arc<SharedState>, blake3_rx: mpsc::Receiver<MeshRemountJob>) {
    while let Ok(msg) = blake3_rx.recv() {
        let job_gen = shared.remount_generation.load(Ordering::SeqCst);
        match msg {
            MeshRemountJob::LegacyBlake3(hex) => {
                if shared.remounted_blake3_contains(&hex) {
                    log::debug!(
                        "mesh remount skip: already remounted blake3={}",
                        &hex[..8.min(hex.len())]
                    );
                    continue;
                }
                let access = shared
                    .auth
                    .lock()
                    .ok()
                    .and_then(|g| g.access_token.clone())
                    .unwrap_or_default();
                if access.is_empty() {
                    log::warn!("mesh remount: no access token; placeholder (sticky until Leave)");
                    if !shared.try_apply_world_remount(
                        hex.clone(),
                        placeholder_error_mesh(),
                        job_gen,
                        RemountedBlake3Update::Unchanged,
                        AssetStatusUpdate::Set("Mesh remount needs access token".into()),
                    ) {
                        log::debug!("mesh remount discard: left during no-token placeholder");
                    }
                    continue;
                }
                // Cheap early-out before HTTP; authoritative gate is try_apply after GET.
                if !shared.remount_apply_allowed(job_gen) {
                    log::debug!(
                        "mesh remount skip GET: generation/wire_cap stale blake3={}",
                        &hex[..8.min(hex.len())]
                    );
                    continue;
                }
                let assets_url = shared.get_assets_url();
                if let Err(blocked) = shared.check_assets_bearer_allowed(&assets_url) {
                    let status = format!("Asset download blocked — {blocked}");
                    log::warn!("{status}");
                    apply_mesh_remount_outcome(
                        &shared,
                        &hex,
                        job_gen,
                        AuthMeshLoad::Placeholder {
                            mesh: placeholder_error_mesh(),
                            status,
                        },
                    );
                    continue;
                }
                let place = try_place_read_for_mesh(&shared);
                let outcome = load_auth_mesh_checked(
                    &shared.assets_operator_gate,
                    &assets_url,
                    &hex,
                    &access,
                    place.as_deref(),
                );
                apply_mesh_remount_outcome(&shared, &hex, job_gen, outcome);
            }
            MeshRemountJob::StaticMeshUri { blake3, uri } => {
                if shared.remounted_blake3_contains(&blake3) {
                    log::debug!(
                        "static mesh remount skip: already remounted blake3={}",
                        &blake3[..8.min(blake3.len())]
                    );
                    continue;
                }
                if !shared.remount_apply_allowed(job_gen) {
                    log::debug!(
                        "static mesh remount skip GET: generation/wire_cap stale blake3={}",
                        &blake3[..8.min(blake3.len())]
                    );
                    continue;
                }
                let assets_url = shared.get_assets_url();
                // Defense-in-depth authority gate BEFORE `try_place_read_for_mesh` so an
                // external-authority URI never triggers even a PlaceRead request to world-server
                // (`load_auth_mesh_for_asset_uri` repeats the same gate for standalone safety; s-814).
                let parsed_authority = match alchemy_protocol::parse_asset_uri(&uri) {
                    Ok(alchemy_protocol::AssetUriRef::Blob { authority, .. }) => authority,
                    _ => {
                        apply_mesh_remount_outcome(
                            &shared,
                            &blake3,
                            job_gen,
                            AuthMeshLoad::Placeholder {
                                mesh: placeholder_error_mesh(),
                                status: "Invalid StaticMesh Asset URI — placeholder".into(),
                            },
                        );
                        continue;
                    }
                };
                if !asset_uri_authority_allowed(parsed_authority, &assets_url) {
                    let status = format!(
                        "Asset URI authority `{}` is not permitted — placeholder",
                        parsed_authority.unwrap_or_default()
                    );
                    log::warn!("{status} (connected assets_url={assets_url})");
                    apply_mesh_remount_outcome(
                        &shared,
                        &blake3,
                        job_gen,
                        AuthMeshLoad::Placeholder {
                            mesh: placeholder_error_mesh(),
                            status,
                        },
                    );
                    continue;
                }
                let access = shared
                    .auth
                    .lock()
                    .ok()
                    .and_then(|g| g.access_token.clone())
                    .unwrap_or_default();
                if access.is_empty() {
                    log::warn!(
                        "static mesh remount: no access token; placeholder (sticky until Leave)"
                    );
                    if !shared.try_apply_world_remount(
                        blake3.clone(),
                        placeholder_error_mesh(),
                        job_gen,
                        RemountedBlake3Update::Unchanged,
                        AssetStatusUpdate::Set("Mesh remount needs access token".into()),
                    ) {
                        log::debug!(
                            "static mesh remount discard: left during no-token placeholder"
                        );
                    }
                    continue;
                }
                if let Err(blocked) = shared.check_assets_bearer_allowed(&assets_url) {
                    let status = format!("Asset download blocked — {blocked}");
                    log::warn!("{status}");
                    apply_mesh_remount_outcome(
                        &shared,
                        &blake3,
                        job_gen,
                        AuthMeshLoad::Placeholder {
                            mesh: placeholder_error_mesh(),
                            status,
                        },
                    );
                    continue;
                }
                let place = try_place_read_for_mesh(&shared);
                let outcome = load_auth_mesh_for_asset_uri_checked(
                    &shared.assets_operator_gate,
                    &assets_url,
                    &uri,
                    &access,
                    place.as_deref(),
                );
                apply_mesh_remount_outcome(&shared, &blake3, job_gen, outcome);
            }
            MeshRemountJob::ClearMeshes(reason) => {
                let warn = reason.clone();
                if shared.try_apply_world_remount_clear_meshes(
                    job_gen,
                    RemountedBlake3Update::Clear,
                    AssetStatusUpdate::Set(reason),
                ) {
                    log::warn!("mesh remount: {warn}");
                } else {
                    log::debug!("mesh remount discard: left during no-mesh Manifest");
                }
            }
        }
    }
    log::info!("mesh-remount worker exit (channel closed)");
}
