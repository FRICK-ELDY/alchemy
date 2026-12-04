//! Credential worker thread + physics-facing publish snapshot (x003d).
//!
//! Guarantees: credential / seal HTTP runs on a dedicated thread; failure keeps the last good
//! snapshot and retries with backoff; publish stops after hard expiry (process stays up);
//! host Room key sync ≈3s probes `GET …/room_key_epoch` first (x00d2 / #405) and **skips**
//! Token reissue when epoch is unchanged. Soft-fail: probe HTTP error / 429 still reissues Token
//! (availability over jti thrift; refresh failure re-arms with backoff, capped by the sync
//! interval). Issue #311: pause / lease-sweep recovery reseals Manifest from shared scene
//! (revision advance → same-loop reseal). `#405`: probe returns `denied_subs`; optional hook
//! reclaims Presence / drops Intent sessions for kicked subs; `force_key_sync` advances the
//! next probe immediately (local IPC after owner kick).
//! Non-guarantees: Zenoh put path (x0042), auth UI; consecutive probe-failure counters before
//! `/tokens` (both guest and host fall through on first probe error); **same-process** dormant
//! reclaim / lease sweep does **not** rebuild XPBD / physics entities when overlay is cleared
//! — only shared scene + Manifest republish (physics may lag until restart or an edit path).
//! Equal-revision world re-GET does not overwrite local scene (no blake3 self-heal);
//! sub-second kick without probe/IPC.

use super::auth_broker::AuthBrokerInbox;
use super::credential_chain::{
    plan_credential_refresh, CredentialRefreshPlan, CredentialSoftDeadlines, HostCredentialChain,
};
use super::http::credential_agent;
use super::room_scene::{fetch_room_scene, install_shared_scene_if_newer, RoomScene};
use super::seal_cache::{seal_failure_kind, ManifestSealCache};
use super::timing::{
    earliest_hard_expire, earliest_hard_expire_wall, publish_allowed_dual, wall_after,
};
use super::verify::RoomTokenVerifier;
use alchemy_protocol::wire_crypto::manifest_seal_blake3_hex;
use alchemy_protocol::{
    LocomotionConfig, LocomotionMode, Message, SceneManifest, DEFAULT_MOVE_SPEED, PROTOCOL_PIN,
};
use anyhow::{anyhow, Context, Result};
use std::fmt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// Max scene re-GET + reseal attempts after `revision_mismatch` / `blake3_mismatch` (#311).
pub const SEAL_SCENE_RESYNC_ATTEMPTS: u32 = 2;

/// Credential worker idle poll when nothing is soft-due.
const CREDENTIAL_WORKER_IDLE: Duration = Duration::from_millis(200);
const CREDENTIAL_BACKOFF_START: Duration = Duration::from_secs(1);
const CREDENTIAL_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// x007e / #405: re-fetch host Token often enough that kick / rotate is adopted before
/// guests keep reading old-key ciphertext for long (soft TTL alone left a minutes-long
/// input window via AEAD prev grace). 3s bounds the post-kick snapshot leak; guests still
/// probe on their own cadence.
const ROOM_KEY_SYNC_INTERVAL: Duration = Duration::from_secs(3);

/// Physics-facing credential / sealed-Manifest surface (x003d).
#[derive(Debug, Clone)]
pub struct HostPublishSnapshot {
    pub publish_allowed: bool,
    pub hard_expire_at: Option<Instant>,
    /// Wall-clock hard expiry (issue #311: Instant may freeze under VM pause).
    pub hard_expire_wall_at: Option<SystemTime>,
    pub host_generation: u64,
    pub manifest_bytes: Vec<u8>,
    pub manifest_revision: u64,
    /// Bumped when the worker rebuilds a sealed Manifest (attest / seal rotate).
    pub manifest_epoch: u64,
}

impl HostPublishSnapshot {
    pub fn from_sealed(
        manifest: &SceneManifest,
        hard_expire_at: Option<Instant>,
        hard_expire_wall_at: Option<SystemTime>,
        manifest_epoch: u64,
    ) -> Self {
        Self {
            publish_allowed: true,
            hard_expire_at,
            hard_expire_wall_at,
            host_generation: manifest.host_generation,
            manifest_bytes: manifest.encode_to_vec(),
            manifest_revision: manifest.revision,
            manifest_epoch,
        }
    }
}

/// `#405` hook after a successful host-role epoch probe: `(epoch, denied_subs)`.
pub type EpochProbeHook = Arc<dyn Fn(u64, Vec<String>) + Send + Sync>;

/// Inputs owned by the credential worker after bootstrap (x003d).
///
/// `scene` is shared with the physics thread so x006d take-out can append entries
/// and force a ManifestSeal rebuild (`force_reseal`).
pub struct CredentialWorkerConfig {
    pub auth_url: String,
    pub world_url: String,
    pub room_id: String,
    pub host_pub: Vec<u8>,
    pub scene: Arc<RwLock<RoomScene>>,
    pub force_reseal: Arc<std::sync::atomic::AtomicBool>,
    /// Shared with AEAD seal/open paths; updated when host Token epoch advances (x007e).
    pub room_aead: crate::room_aead::SharedRoomAead,
    /// Parent `HostSupervisor` AUTH_PUSH inbox (x009f); empty when IPC unused.
    pub auth_broker: AuthBrokerInbox,
    /// When true, run the next room_key_epoch probe immediately (#405 local kick IPC).
    pub force_key_sync: Arc<std::sync::atomic::AtomicBool>,
    /// After a successful epoch probe with `denied_subs` present (#405).
    pub on_epoch_probe: Option<EpochProbeHook>,
}

fn combined_hard_expire(
    creds: &HostCredentialChain,
    seal_cache: &ManifestSealCache,
) -> Option<Instant> {
    earliest_hard_expire(&[
        creds.auth_hard_expire_at,
        Some(creds.host_hard_expire_at),
        Some(creds.attest_hard_expire_at),
        if seal_cache.seal.is_empty() {
            None
        } else {
            Some(seal_cache.hard_expire_at)
        },
    ])
}

fn combined_hard_expire_wall(
    creds: &HostCredentialChain,
    seal_cache: &ManifestSealCache,
) -> Option<SystemTime> {
    earliest_hard_expire_wall(&[
        creds.auth_hard_expire_wall_at,
        Some(creds.host_hard_expire_wall_at),
        Some(creds.attest_hard_expire_wall_at),
        if seal_cache.seal.is_empty() {
            None
        } else {
            Some(seal_cache.hard_expire_wall_at)
        },
    ])
}

/// Apply a successful sealed Manifest into the shared snapshot (testable helper).
pub fn write_snapshot_on_success(
    snapshot: &mut HostPublishSnapshot,
    manifest: &SceneManifest,
    hard_expire_at: Option<Instant>,
    hard_expire_wall_at: Option<SystemTime>,
) {
    let epoch = snapshot.manifest_epoch.wrapping_add(1);
    *snapshot =
        HostPublishSnapshot::from_sealed(manifest, hard_expire_at, hard_expire_wall_at, epoch);
}

pub fn build_manifest_from_scene(
    room_id: &str,
    scene: &RoomScene,
    host_pub: Vec<u8>,
    host_attestation: String,
    world_seal: String,
    host_generation: u64,
) -> SceneManifest {
    let loco = scene.locomotion.unwrap_or(LocomotionConfig {
        mode: LocomotionMode::Noclip.into(),
        move_speed: DEFAULT_MOVE_SPEED,
    });
    SceneManifest {
        room_id: room_id.to_string(),
        revision: scene.revision,
        entries: scene.entries.clone(),
        locomotion: Some(loco),
        protocol_pin: PROTOCOL_PIN.to_string(),
        host_pub,
        host_attestation,
        world_seal,
        host_generation,
    }
}

/// Build Manifest body (empty seal), obtain/cache world seal, return publishable Manifest.
pub fn ensure_sealed_manifest(
    room_id: &str,
    scene: &RoomScene,
    host_pub: &[u8],
    creds: &HostCredentialChain,
    world_url: &str,
    seal_cache: &mut ManifestSealCache,
) -> Result<SceneManifest> {
    let mut manifest = build_manifest_from_scene(
        room_id,
        scene,
        host_pub.to_vec(),
        creds.host_attestation.clone(),
        String::new(),
        creds.host_generation,
    );
    let body_hex = manifest_seal_blake3_hex(&manifest);
    seal_cache
        .ensure(
            world_url,
            room_id,
            &creds.host_token,
            &creds.pop_key,
            manifest.revision,
            &body_hex,
            &creds.host_attestation,
        )
        .context("ensure ManifestSeal")?;
    manifest.world_seal = seal_cache.seal.clone();
    Ok(manifest)
}

/// Mark seal soft-due so the next worker loop retries even if credential soft
/// deadlines already advanced (attest succeeded, seal HTTP failed).
pub fn force_seal_retry(seal_cache: &mut ManifestSealCache, pending_seal: &mut bool) {
    *pending_seal = true;
    seal_cache.refresh_at = Instant::now();
    seal_cache.refresh_wall_at = SystemTime::now();
}

/// Whether a seal error should trigger scene re-GET before reseal (issue #311 path a).
pub fn should_resync_scene_for_seal_err(err: &anyhow::Error) -> bool {
    seal_failure_kind(err).is_scene_stale()
}

/// Root error: scene re-GET did not raise revision (fail-closed; not budget exhaust).
///
/// Must be constructed with [`anyhow::Error::new`] / `From` — anyhow `.context(T)` does **not**
/// keep `T` downcastable (same typed-only policy as [`AuthRejectedError`](super::credential_chain::AuthRejectedError)).
#[derive(Debug)]
pub struct SceneResyncNoAdvance {
    /// Underlying seal failure classification (for logs; equal-revision does not self-heal).
    pub seal_kind: super::seal_cache::ManifestSealFailure,
}

impl fmt::Display for SceneResyncNoAdvance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "scene resync did not advance revision (seal={:?}); refusing to reseal same scene",
            self.seal_kind
        )
    }
}

impl std::error::Error for SceneResyncNoAdvance {}

/// `seal_with_scene_resync` failed because re-GET did not raise revision (not budget exhaust).
pub fn is_scene_resync_no_advance(err: &anyhow::Error) -> bool {
    err.chain()
        .any(|c| c.downcast_ref::<SceneResyncNoAdvance>().is_some())
}

/// Seal with optional scene resync on revision/blake3 mismatch (testable via closures).
///
/// `resync` must return whether shared scene **advanced** (`true`). Equal revision does **not**
/// overwrite local entries ([`install_shared_scene_if_newer`]) — so `blake3_mismatch` with the
/// same revision (local pollution) fails closed here and does **not** self-heal. A no-op re-GET
/// does not consume the resync budget; we refuse to reseal the same scene forever.
pub fn seal_with_scene_resync<S, R>(
    max_resync: u32,
    mut seal: S,
    mut resync: R,
) -> Result<SceneManifest>
where
    S: FnMut() -> Result<SceneManifest>,
    R: FnMut() -> Result<bool>,
{
    let mut attempt = 0u32;
    loop {
        match seal() {
            Ok(manifest) => return Ok(manifest),
            Err(err) if should_resync_scene_for_seal_err(&err) && attempt < max_resync => {
                log::warn!(
                    "manifest seal scene stale ({err:#}); resync scene (attempt {}/{max_resync})",
                    attempt.saturating_add(1)
                );
                let advanced = resync().context("resync shared scene after seal mismatch")?;
                if !advanced {
                    // Root typed error (downcastable). Do not use `.context(SceneResyncNoAdvance)` —
                    // anyhow context layers are Display-only and fail downcast.
                    return Err(anyhow::Error::new(SceneResyncNoAdvance {
                        seal_kind: seal_failure_kind(&err),
                    }));
                }
                attempt = attempt.saturating_add(1);
            }
            Err(err) => return Err(err),
        }
    }
}

/// Fetch world composed scene and install when **strictly newer** (dormant reclaim / lease sweep).
///
/// Returns `Ok(false)` when world revision ≤ shared (no overwrite). Does **not** sync XPBD /
/// physics entities — caller reseals Manifest only (#311; physics rebuild is out of scope).
pub fn refresh_shared_scene_from_world(
    shared: &Arc<RwLock<RoomScene>>,
    world_url: &str,
    room_id: &str,
    host_token: &str,
    pop_key: &alchemy_protocol::wire_crypto::SigningKey,
) -> Result<bool> {
    let incoming = fetch_room_scene(world_url, room_id, host_token, pop_key)
        .context("fetch room scene for credential resync")?;
    let applied = install_shared_scene_if_newer(shared, incoming)?;
    if applied {
        log::info!("credential worker: shared scene advanced after world re-GET");
    }
    Ok(applied)
}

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

                let mut plan =
                    plan_credential_refresh(now, now_wall, CredentialSoftDeadlines::from_chain(&creds));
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
                let external_reseal = cfg
                    .force_reseal
                    .swap(false, Ordering::SeqCst);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_snapshot_on_success_bumps_epoch_and_enables_publish() {
        let mut snap = HostPublishSnapshot {
            publish_allowed: false,
            hard_expire_at: Some(Instant::now() - Duration::from_secs(1)),
            hard_expire_wall_at: Some(SystemTime::now() - Duration::from_secs(1)),
            host_generation: 1,
            manifest_bytes: vec![],
            manifest_revision: 0,
            manifest_epoch: 3,
        };
        let manifest = SceneManifest {
            room_id: "local".into(),
            revision: 7,
            entries: vec![],
            locomotion: None,
            protocol_pin: PROTOCOL_PIN.to_string(),
            host_pub: vec![0; 32],
            host_attestation: "attest".into(),
            world_seal: "seal".into(),
            host_generation: 2,
        };
        let hard = Instant::now() + Duration::from_secs(30);
        let hard_wall = SystemTime::now() + Duration::from_secs(30);
        write_snapshot_on_success(&mut snap, &manifest, Some(hard), Some(hard_wall));
        assert!(snap.publish_allowed);
        assert_eq!(snap.manifest_epoch, 4);
        assert_eq!(snap.manifest_revision, 7);
        assert_eq!(snap.host_generation, 2);
        assert!(!snap.manifest_bytes.is_empty());
    }

    #[test]
    fn force_seal_retry_marks_pending_and_soft_due() {
        let mut seal = ManifestSealCache::empty();
        seal.refresh_at = Instant::now() + Duration::from_secs(3600);
        seal.refresh_wall_at = SystemTime::now() + Duration::from_secs(3600);
        let mut pending = false;
        force_seal_retry(&mut seal, &mut pending);
        assert!(pending);
        assert!(seal.refresh_at <= Instant::now());
        assert!(seal.refresh_wall_at <= SystemTime::now());
    }

    #[test]
    fn seal_failure_path_does_not_write_snapshot() {
        // Contract: on ensure_sealed_manifest Err, worker calls force_seal_retry and
        // must not call write_snapshot_on_success (snapshot stays at previous epoch).
        let before = HostPublishSnapshot {
            publish_allowed: true,
            hard_expire_at: Some(Instant::now() + Duration::from_secs(10)),
            hard_expire_wall_at: Some(SystemTime::now() + Duration::from_secs(10)),
            host_generation: 9,
            manifest_bytes: vec![1, 2, 3],
            manifest_revision: 1,
            manifest_epoch: 5,
        };
        let mut snap = before.clone();
        let mut pending = false;
        let mut seal = ManifestSealCache::empty();
        seal.refresh_at = Instant::now() + Duration::from_secs(60);
        // Simulate Err branch only:
        force_seal_retry(&mut seal, &mut pending);
        assert_eq!(snap.manifest_epoch, before.manifest_epoch);
        assert_eq!(snap.manifest_bytes, before.manifest_bytes);
        assert!(pending);
        // Success path would bump epoch:
        let manifest = SceneManifest {
            room_id: "local".into(),
            revision: 1,
            entries: vec![],
            locomotion: None,
            protocol_pin: PROTOCOL_PIN.to_string(),
            host_pub: vec![0; 32],
            host_attestation: "a".into(),
            world_seal: "s".into(),
            host_generation: 9,
        };
        write_snapshot_on_success(
            &mut snap,
            &manifest,
            Some(Instant::now() + Duration::from_secs(30)),
            Some(SystemTime::now() + Duration::from_secs(30)),
        );
        assert_eq!(snap.manifest_epoch, 6);
    }

    #[test]
    fn seal_with_scene_resync_retries_on_revision_mismatch() {
        use super::super::seal_cache::{ManifestSealFailure, ManifestSealRequestError};
        let mut seal_calls = 0u32;
        let mut resync_calls = 0u32;
        let manifest = SceneManifest {
            room_id: "r".into(),
            revision: 2,
            entries: vec![],
            locomotion: None,
            protocol_pin: PROTOCOL_PIN.to_string(),
            host_pub: vec![0; 32],
            host_attestation: "a".into(),
            world_seal: "s".into(),
            host_generation: 1,
        };
        let got = seal_with_scene_resync(
            2,
            || {
                seal_calls += 1;
                if seal_calls == 1 {
                    Err(ManifestSealRequestError {
                        kind: ManifestSealFailure::RevisionMismatch,
                        status: 422,
                        body: r#"{"error":"revision_mismatch"}"#.into(),
                    }
                    .into())
                } else {
                    Ok(manifest.clone())
                }
            },
            || {
                resync_calls += 1;
                Ok(true)
            },
        )
        .expect("recovers after resync");
        assert_eq!(got.revision, 2);
        assert_eq!(seal_calls, 2);
        assert_eq!(resync_calls, 1);
    }

    #[test]
    fn seal_with_scene_resync_stops_after_budget() {
        use super::super::seal_cache::{ManifestSealFailure, ManifestSealRequestError};
        let mut seal_calls = 0u32;
        let err = seal_with_scene_resync(
            2,
            || {
                seal_calls += 1;
                Err(ManifestSealRequestError {
                    kind: ManifestSealFailure::RevisionMismatch,
                    status: 422,
                    body: r#"{"error":"revision_mismatch"}"#.into(),
                }
                .into())
            },
            || Ok(true),
        )
        .expect_err("budget exhausted");
        assert!(should_resync_scene_for_seal_err(&err));
        // initial + 2 resync retries = 3 seal attempts
        assert_eq!(seal_calls, 3);
    }

    #[test]
    fn seal_with_scene_resync_fails_when_scene_does_not_advance() {
        use super::super::seal_cache::{ManifestSealFailure, ManifestSealRequestError};
        let mut seal_calls = 0u32;
        let mut resync_calls = 0u32;
        let err = seal_with_scene_resync(
            2,
            || {
                seal_calls += 1;
                Err(ManifestSealRequestError {
                    kind: ManifestSealFailure::RevisionMismatch,
                    status: 422,
                    body: r#"{"error":"revision_mismatch"}"#.into(),
                }
                .into())
            },
            || {
                resync_calls += 1;
                Ok(false)
            },
        )
        .expect_err("no-advance must fail closed");
        assert!(is_scene_resync_no_advance(&err));
        let marker = err
            .downcast_ref::<SceneResyncNoAdvance>()
            .expect("root is SceneResyncNoAdvance");
        assert_eq!(marker.seal_kind, ManifestSealFailure::RevisionMismatch);
        // String-only / Display context must not count (typed root only).
        assert!(!is_scene_resync_no_advance(&anyhow!(
            "scene resync did not advance revision (seal=RevisionMismatch); refusing to reseal same scene"
        )));
        assert!(!is_scene_resync_no_advance(&anyhow!("inner").context(
            SceneResyncNoAdvance {
                seal_kind: ManifestSealFailure::RevisionMismatch,
            }
        )));
        assert_eq!(seal_calls, 1);
        assert_eq!(resync_calls, 1);
    }
}
