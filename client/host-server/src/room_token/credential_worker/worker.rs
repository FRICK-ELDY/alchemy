//! Background credential refresh thread (`spawn_credential_worker`) and `room_key_epoch` probe.

use super::super::credential_chain::{
    plan_credential_refresh, CredentialRefreshPlan, CredentialSoftDeadlines, HostCredentialChain,
};
use super::super::http::credential_agent;
use super::super::seal_cache::ManifestSealCache;
use super::super::timing::{publish_allowed_dual, wall_after};
use super::super::verify::RoomTokenVerifier;
use super::seal::{
    combined_hard_expire, combined_hard_expire_wall, ensure_sealed_manifest, force_seal_retry,
    is_scene_resync_no_advance, refresh_shared_scene_from_world, seal_with_scene_resync,
    should_resync_scene_for_seal_err, write_snapshot_on_success, CredentialWorkerConfig,
    HostPublishSnapshot, SEAL_SCENE_RESYNC_ATTEMPTS,
};
use anyhow::{anyhow, Context, Result};
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// Credential worker idle poll when nothing is soft-due.
const CREDENTIAL_WORKER_IDLE: Duration = Duration::from_millis(200);
const CREDENTIAL_BACKOFF_START: Duration = Duration::from_secs(1);
const CREDENTIAL_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// x007e / #405: re-fetch host Token often enough that kick / rotate is adopted before
/// guests keep reading old-key ciphertext for long (soft TTL alone left a minutes-long
/// input window via AEAD prev grace). 3s bounds the post-kick snapshot leak; guests still
/// probe on their own cadence.
const ROOM_KEY_SYNC_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Debug, serde::Deserialize)]
struct EpochProbeResponse {
    room_key_epoch: u64,
    /// Host-role probes only (#405). `None` when omitted (guest Token / older world)
    /// — do **not** treat as empty list (would wipe IPC `KICK_EVICT` denials).
    #[serde(default)]
    denied_subs: Option<Vec<String>>,
}

/// `GET …/room_key_epoch` with host Room Token (x00d2 / #405; no PoP).
fn fetch_room_key_epoch_probe(
    world_url: &str,
    room_id: &str,
    host_token: &str,
) -> Result<EpochProbeResponse> {
    let base = world_url.trim_end_matches('/');
    let url = format!("{base}/api/v1/rooms/{room_id}/room_key_epoch");
    let authz = format!("Bearer {host_token}");
    match credential_agent()
        .get(&url)
        .set("authorization", &authz)
        .call()
    {
        Ok(resp) => resp.into_json().context("parse room_key_epoch response"),
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err(anyhow!(
                "room_key_epoch probe failed status={code} body={body}"
            ))
        }
        Err(err) => Err(err).context("room_key_epoch probe request"),
    }
}

/// Spawn background auth → Room Token → attestation → seal refresh (x003d).
pub fn spawn_credential_worker(
    snapshot: Arc<RwLock<HostPublishSnapshot>>,
    mut creds: HostCredentialChain,
    mut seal_cache: ManifestSealCache,
    verifier: Arc<RoomTokenVerifier>,
    cfg: CredentialWorkerConfig,
) {
    thread::Builder::new()
        .name("credential-refresh".into())
        .spawn(move || {
            let mut backoff = CREDENTIAL_BACKOFF_START;
            let mut pending_seal = false;
            let mut next_room_key_sync = Instant::now() + ROOM_KEY_SYNC_INTERVAL;
            let mut next_room_key_sync_wall = wall_after(ROOM_KEY_SYNC_INTERVAL);
            loop {
                let now = Instant::now();
                let now_wall = SystemTime::now();
                {
                    let Ok(mut snap) = snapshot.write() else {
                        log::error!("credential snapshot RwLock poisoned; stopping worker");
                        return;
                    };
                    if snap.publish_allowed
                        && !publish_allowed_dual(
                            now,
                            snap.hard_expire_at,
                            now_wall,
                            snap.hard_expire_wall_at,
                            true,
                        )
                    {
                        log::error!(
                            "credential hard expiry reached; stopping Manifest/Frame/snapshot publish (host process stays up)"
                        );
                        snap.publish_allowed = false;
                    }
                }

                // x009f: apply parent AUTH_PUSH before planning soft-refresh layers.
                let parent_pushed = match cfg.auth_broker.take() {
                    Some(push) => match creds.apply_parent_auth_push(&push) {
                        Ok(_) => {
                            // Extend publish hard-expiry immediately so a late push before auth
                            // hard-expire re-enables the gate without waiting for host Token HTTP.
                            if let Ok(mut snap) = snapshot.write() {
                                snap.hard_expire_at = combined_hard_expire(&creds, &seal_cache);
                                snap.hard_expire_wall_at =
                                    combined_hard_expire_wall(&creds, &seal_cache);
                                if publish_allowed_dual(
                                    Instant::now(),
                                    snap.hard_expire_at,
                                    SystemTime::now(),
                                    snap.hard_expire_wall_at,
                                    true,
                                ) {
                                    snap.publish_allowed = true;
                                }
                            }
                            true
                        }
                        Err(err) => {
                            log::warn!("parent AUTH_PUSH not applied: {err:#}");
                            false
                        }
                    },
                    None => false,
                };

                let mut plan = plan_credential_refresh(
                    now,
                    now_wall,
                    CredentialSoftDeadlines::from_chain(&creds),
                );
                if parent_pushed {
                    // Always re-issue host Token after a broker push (Bearer may be rotated).
                    plan = Some(match plan {
                        Some(mut p) => {
                            p.refresh_host = true;
                            p.refresh_auth = false;
                            p
                        }
                        None => CredentialRefreshPlan {
                            refresh_auth: false,
                            refresh_host: true,
                            refresh_attest: false,
                        },
                    });
                }
                // Advance `next_room_key_sync` only after a successful probe/refresh (below);
                // on failure, backoff + short re-arm keep the ≈3s guarantee closer.
                // Wall OR Instant so VM pause cannot defer epoch probe past wall (#311).
                // #405: local kick IPC sets force_key_sync for an immediate probe.
                let forced_key_sync = cfg
                    .force_key_sync
                    .swap(false, std::sync::atomic::Ordering::SeqCst);
                let key_sync_due = forced_key_sync
                    || now >= next_room_key_sync
                    || now_wall >= next_room_key_sync_wall;
                let mut key_sync_needs_token = false;
                if key_sync_due {
                    // x00d2 / #405: lightweight epoch GET (+ denied_subs) before Token reissue.
                    match fetch_room_key_epoch_probe(
                        &cfg.world_url,
                        &cfg.room_id,
                        &creds.host_token,
                    ) {
                        Ok(probe) if probe.room_key_epoch == creds.room_key_epoch => {
                            log::debug!(
                                "credential worker: room_key_epoch probe unchanged epoch={}",
                                probe.room_key_epoch
                            );
                            if let (Some(hook), Some(denied)) =
                                (cfg.on_epoch_probe.as_ref(), probe.denied_subs)
                            {
                                hook(probe.room_key_epoch, denied);
                            }
                            next_room_key_sync = Instant::now() + ROOM_KEY_SYNC_INTERVAL;
                            next_room_key_sync_wall = wall_after(ROOM_KEY_SYNC_INTERVAL);
                        }
                        Ok(probe) => {
                            log::info!(
                                "credential worker: room_key_epoch probe world={} live={}; refresh host Token",
                                probe.room_key_epoch,
                                creds.room_key_epoch
                            );
                            if let (Some(hook), Some(denied)) =
                                (cfg.on_epoch_probe.as_ref(), probe.denied_subs)
                            {
                                hook(probe.room_key_epoch, denied);
                            }
                            key_sync_needs_token = true;
                        }
                        Err(err) => {
                            log::warn!(
                                "credential worker: room_key_epoch probe failed: {err:#}; refresh host Token"
                            );
                            key_sync_needs_token = true;
                        }
                    }
                    if key_sync_needs_token {
                        plan = Some(match plan {
                            Some(mut p) => {
                                p.refresh_host = true;
                                p
                            }
                            None => CredentialRefreshPlan {
                                refresh_auth: false,
                                refresh_host: true,
                                refresh_attest: false,
                            },
                        });
                    }
                }
                let external_reseal = cfg.force_reseal.swap(false, Ordering::SeqCst);
                let seal_due = pending_seal
                    || external_reseal
                    || now >= seal_cache.refresh_at
                    || now_wall >= seal_cache.refresh_wall_at;
                if plan.is_none() && !seal_due {
                    thread::sleep(CREDENTIAL_WORKER_IDLE);
                    continue;
                }

                let refresh_result = (|| -> Result<bool> {
                    let mut attest_rotated = false;
                    let mut room_aead_advanced = false;
                    // Same-iteration seal trigger when post-host-token scene re-GET advanced
                    // revision (parity with edit/inventory_* install → reseal).
                    let mut scene_advanced = false;
                    if let Some(plan) = plan {
                        let refreshed_host = plan.refresh_host;
                        attest_rotated = creds.apply_credential_plan(
                            plan,
                            &cfg.auth_url,
                            &cfg.world_url,
                            &cfg.room_id,
                            &cfg.host_pub,
                            verifier.as_ref(),
                        )?;
                        if refreshed_host {
                            // Grace ≈ Token TTL (hard expiry delta); fall back to 300s.
                            let grace = creds
                                .host_hard_expire_at
                                .checked_duration_since(Instant::now())
                                .unwrap_or(crate::room_aead::DEFAULT_PREV_GRACE);
                            // Poison must fail the refresh so `next_room_key_sync` does not
                            // advance as if the new epoch were applied.
                            let mut keys = cfg
                                .room_aead
                                .write()
                                .map_err(|_| anyhow!("room_aead RwLock poisoned"))?;
                            room_aead_advanced = keys.apply_token_key(
                                creds.room_key,
                                creds.room_key_epoch,
                                grace,
                                creds.room_key_prev,
                            );
                            // Dormant reclaim / lease sweep may bump overlay revision — not
                            // warmup-only: shared scene advance must reseal Manifest like
                            // edit/inventory. Physics/XPBD entity sync is intentionally omitted
                            // (module Non-guarantees).
                            match refresh_shared_scene_from_world(
                                &cfg.scene,
                                &cfg.world_url,
                                &cfg.room_id,
                                &creds.host_token,
                                &creds.pop_key,
                            ) {
                                Ok(true) => {
                                    scene_advanced = true;
                                    force_seal_retry(&mut seal_cache, &mut pending_seal);
                                }
                                Ok(false) => {}
                                Err(err) => {
                                    log::warn!(
                                        "credential worker: post-host-token scene refresh failed: {err:#}"
                                    );
                                }
                            }
                        }
                    }
                    let need_seal = attest_rotated
                        || seal_due
                        || scene_advanced
                        || seal_cache.seal.is_empty();
                    if need_seal {
                        let manifest = seal_with_scene_resync(
                            SEAL_SCENE_RESYNC_ATTEMPTS,
                            || {
                                let scene = cfg
                                    .scene
                                    .read()
                                    .map_err(|_| anyhow!("scene RwLock poisoned"))?
                                    .clone();
                                ensure_sealed_manifest(
                                    &cfg.room_id,
                                    &scene,
                                    &cfg.host_pub,
                                    &creds,
                                    &cfg.world_url,
                                    &mut seal_cache,
                                )
                            },
                            || {
                                refresh_shared_scene_from_world(
                                    &cfg.scene,
                                    &cfg.world_url,
                                    &cfg.room_id,
                                    &creds.host_token,
                                    &creds.pop_key,
                                )
                            },
                        )
                        .inspect_err(|err| {
                            force_seal_retry(&mut seal_cache, &mut pending_seal);
                            // Retry take-out reseal after transient seal failure.
                            if external_reseal {
                                cfg.force_reseal.store(true, Ordering::SeqCst);
                            }
                            if is_scene_resync_no_advance(err) {
                                // One no-advance re-GET — not "exhausted SEAL_SCENE_RESYNC_ATTEMPTS".
                                log::warn!(
                                    "manifest seal stale but scene revision unchanged after re-GET: {err:#}"
                                );
                            } else if should_resync_scene_for_seal_err(err) {
                                log::warn!(
                                    "manifest seal still stale after {} scene resync(s): {err:#}",
                                    SEAL_SCENE_RESYNC_ATTEMPTS
                                );
                            }
                        })?;
                        pending_seal = false;
                        let hard = combined_hard_expire(&creds, &seal_cache);
                        let hard_wall = combined_hard_expire_wall(&creds, &seal_cache);
                        let Ok(mut snap) = snapshot.write() else {
                            return Err(anyhow!("credential snapshot RwLock poisoned"));
                        };
                        write_snapshot_on_success(&mut snap, &manifest, hard, hard_wall);
                        if attest_rotated {
                            log::info!(
                                "credential worker: sealed Manifest ready (HostAttestation rotated, epoch={})",
                                snap.manifest_epoch
                            );
                        } else {
                            log::info!(
                                "credential worker: sealed Manifest ready (ManifestSeal refresh, epoch={})",
                                snap.manifest_epoch
                            );
                        }
                    } else {
                        // Auth/host soft refresh without attest: extend hard expiry only.
                        let hard = combined_hard_expire(&creds, &seal_cache);
                        let hard_wall = combined_hard_expire_wall(&creds, &seal_cache);
                        let Ok(mut snap) = snapshot.write() else {
                            return Err(anyhow!("credential snapshot RwLock poisoned"));
                        };
                        snap.hard_expire_at = hard;
                        snap.hard_expire_wall_at = hard_wall;
                        snap.publish_allowed = true;
                        snap.host_generation = creds.host_generation;
                        if room_aead_advanced {
                            // Force physics to re-put Manifest under the new AEAD epoch
                            // without waiting for MANIFEST_REPUBLISH (x007e).
                            snap.manifest_epoch = snap.manifest_epoch.saturating_add(1);
                            log::info!(
                                "credential worker: room_key epoch advanced; bump manifest_epoch={} for AEAD re-put",
                                snap.manifest_epoch
                            );
                        }
                    }
                    if room_aead_advanced && need_seal {
                        // Seal path already bumped epoch via write_snapshot_on_success;
                        // still log for operators.
                        log::info!("credential worker: room_key epoch advanced with seal rebuild");
                    }
                    Ok(attest_rotated)
                })();

                match refresh_result {
                    Ok(_) => {
                        backoff = CREDENTIAL_BACKOFF_START;
                        if key_sync_due {
                            next_room_key_sync = Instant::now() + ROOM_KEY_SYNC_INTERVAL;
                            next_room_key_sync_wall = wall_after(ROOM_KEY_SYNC_INTERVAL);
                        }
                        thread::sleep(CREDENTIAL_WORKER_IDLE);
                    }
                    Err(err) => {
                        log::warn!(
                            "credential refresh failed (retry with backoff; keeping last good snapshot): {err:#}"
                        );
                        if key_sync_due && key_sync_needs_token {
                            // Fail-closed soft retry: do not wait a full 15s after a sync miss.
                            let retry = backoff.min(ROOM_KEY_SYNC_INTERVAL);
                            next_room_key_sync = Instant::now() + retry;
                            next_room_key_sync_wall = wall_after(retry);
                        }
                        thread::sleep(backoff);
                        backoff = backoff.saturating_mul(2).min(CREDENTIAL_BACKOFF_MAX);
                    }
                }
            }
        })
        .expect("spawn credential-refresh");
}
