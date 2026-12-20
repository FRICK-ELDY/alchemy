//! `HostPublishSnapshot`, `CredentialWorkerConfig`, Manifest sealing, and scene-resync retry (#311).

use super::super::auth_broker::AuthBrokerInbox;
use super::super::credential_chain::HostCredentialChain;
use super::super::room_scene::{fetch_room_scene, install_shared_scene_if_newer, RoomScene};
use super::super::seal_cache::{seal_failure_kind, ManifestSealCache};
use super::super::timing::{earliest_hard_expire, earliest_hard_expire_wall};
use alchemy_protocol::wire_crypto::manifest_seal_blake3_hex;
use alchemy_protocol::{
    LocomotionConfig, LocomotionMode, Message, SceneManifest, DEFAULT_MOVE_SPEED, PROTOCOL_PIN,
};
use anyhow::{Context, Result};
use std::fmt;
use std::sync::{Arc, RwLock};
use std::time::{Instant, SystemTime};

/// Max scene re-GET + reseal attempts after `revision_mismatch` / `blake3_mismatch` (#311).
pub const SEAL_SCENE_RESYNC_ATTEMPTS: u32 = 2;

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

pub(super) fn combined_hard_expire(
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

pub(super) fn combined_hard_expire_wall(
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
/// keep `T` downcastable (same typed-only policy as [`AuthRejectedError`](super::super::credential_chain::AuthRejectedError)).
#[derive(Debug)]
pub struct SceneResyncNoAdvance {
    /// Underlying seal failure classification (for logs; equal-revision does not self-heal).
    pub seal_kind: super::super::seal_cache::ManifestSealFailure,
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
