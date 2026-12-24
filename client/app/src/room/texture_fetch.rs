//! Generation-gated background `Texture2D` fetch & PNG decode worker (s-1102).
//!
//! Guarantees:
//! - Snapshots each job's independent `Texture2D` session `fetch_generation` (unaffected by
//!   GLB-only `ClearMeshes`) and commits decoded RGBA8 textures only through
//!   [`SharedState::try_apply_texture_fetch_ok`] (discarding late results after Leave / re-Join /
//!   host-generation reset / endpoint switch).
//! - Rejects unknown external authorities before requesting `PlaceRead` from `world-server`
//!   (zero network traffic on foreign `alch://` hosts).
//! - Marks failed/rejected keys in the session failure cache so broken textures fall back to
//!   1×1 defaults without retry storms.
//!
//! Non-guarantees:
//! - Mid-stream HTTP cancellation beyond `ureq` timeouts.
//! - GPU texture allocation (performed on the render thread in `SceneGpu::apply_pending_texture_uploads`).

use std::sync::{mpsc, Arc};
use std::thread;

use anyhow::{Context, Result};

use crate::api::assets_fetch::{
    fetch_texture2d_rgba_checked_with_allowlist, resolve_asset_uri_target, try_place_read_for_mesh,
    AssetUriTarget,
};
use crate::material::TEXTURE_CACHE_DEFAULT_MAX_ENTRIES;
use crate::scene::{SharedState, TextureFetchJob};

/// Spawn the background `texture-fetch` worker thread for an active room session (s-1102).
pub(super) fn spawn_texture_fetch_worker(
    shared: &Arc<SharedState>,
) -> Result<mpsc::SyncSender<TextureFetchJob>> {
    let (tx, rx) = mpsc::sync_channel::<TextureFetchJob>(TEXTURE_CACHE_DEFAULT_MAX_ENTRIES);
    let shared_worker = Arc::clone(shared);
    thread::Builder::new()
        .name("texture-fetch".into())
        .spawn(move || texture_fetch_loop(shared_worker, rx))
        .context("spawn texture-fetch")?;
    Ok(tx)
}

fn texture_fetch_loop(shared: Arc<SharedState>, rx: mpsc::Receiver<TextureFetchJob>) {
    while let Ok(job) = rx.recv() {
        let job_gen = job.generation;
        if shared.texture_key_settled(&job.key) {
            continue;
        }
        if !shared.texture_fetch_apply_allowed(job_gen) {
            continue;
        }
        let assets_url = shared.get_assets_url();
        let allowed_external = shared.get_federated_asset_authorities();
        // Defense-in-depth authority gate BEFORE `try_place_read_for_mesh` so unapproved
        // external-authority Texture2D URIs never even trigger a PlaceRead HTTP call to world-server.
        let target = match resolve_asset_uri_target(&job.uri, &assets_url, &allowed_external) {
            Ok(t) => t,
            Err(reason) => {
                log::warn!(
                    "Texture2D URI rejected ({reason}): {} (connected assets_url={assets_url})",
                    job.uri
                );
                shared.try_mark_texture_fetch_failed(job.key, job_gen);
                continue;
            }
        };
        let access = shared
            .auth
            .lock()
            .ok()
            .and_then(|g| g.access_token.clone())
            .unwrap_or_default();
        if matches!(target, AssetUriTarget::ConnectedAssets { .. }) {
            if let Err(blocked) = shared.check_assets_bearer_allowed(&assets_url) {
                log::warn!("Texture2D fetch blocked by operator gate: {blocked}");
                shared.try_mark_texture_fetch_failed(job.key, job_gen);
                continue;
            }
            if access.is_empty() {
                log::warn!("Texture2D fetch skipped: missing access token");
                shared.try_mark_texture_fetch_failed(job.key, job_gen);
                continue;
            }
        }
        let place = try_place_read_for_mesh(&shared);
        match fetch_texture2d_rgba_checked_with_allowlist(
            &shared.assets_operator_gate,
            &assets_url,
            &allowed_external,
            &job.uri,
            &access,
            place.as_deref(),
        ) {
            Ok(decoded) => {
                let (w, h) = (decoded.width, decoded.height);
                if shared.try_apply_texture_fetch_ok(job.key, decoded, job_gen) {
                    log::info!(
                        "Texture2D decoded and queued for GPU upload: {}x{} ({:?})",
                        w,
                        h,
                        job.key.color_space
                    );
                } else {
                    log::debug!("Texture2D fetch discard: generation/wire_cap changed during GET");
                }
            }
            Err(err) => {
                log::warn!("Texture2D fetch failed ({err}); keeping 1x1 fallback");
                shared.try_mark_texture_fetch_failed(job.key, job_gen);
            }
        }
    }
    log::info!("texture-fetch worker exit (channel closed)");
}
