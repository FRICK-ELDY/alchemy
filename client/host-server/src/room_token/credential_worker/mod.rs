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
//!
//! ## Submodules
//!
//! - `seal`: `HostPublishSnapshot`, `CredentialWorkerConfig`, Manifest sealing, and scene-resync retry
//! - `worker`: background refresh thread (`spawn_credential_worker`) and `room_key_epoch` probe

mod seal;
mod worker;

#[cfg(test)]
mod tests;

pub use seal::{
    build_manifest_from_scene, ensure_sealed_manifest, force_seal_retry,
    is_scene_resync_no_advance, refresh_shared_scene_from_world, seal_with_scene_resync,
    should_resync_scene_for_seal_err, write_snapshot_on_success, CredentialWorkerConfig,
    HostPublishSnapshot, SceneResyncNoAdvance, SEAL_SCENE_RESYNC_ATTEMPTS,
};
pub use worker::spawn_credential_worker;
