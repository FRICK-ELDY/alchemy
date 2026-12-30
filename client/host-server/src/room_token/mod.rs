//! Room Token verification against world-server JWKS + auth-gated token fetch.
//!
//! Guarantees: RS256 verify + iss/aud/exp/room_id checks; Room Token issued only with auth JWT.
//! x0021: verify never does HTTP on the input path (SWR + background refresh).
//! x0040: JWKS soft TTL (SWR) + **hard stale TTL** — beyond hard, bind verify fails closed
//! until background refresh succeeds (revoked world keys cannot be used forever).
//! Long-running host: `HostCredentialChain` (auth → Room Token → HostAttestation) plus
//! `ManifestSealCache` (body blake3 → world seal).
//! x0039: seal request includes `host_attestation`; world rejects non-canonical blake3.
//! x003d: credential / seal HTTP runs on a dedicated worker; physics reads
//! [`HostPublishSnapshot`] only. Soft-deadline refresh failure retries with backoff and
//! keeps the last good snapshot. **Fail-closed** means stop publishing after hard expiry
//! (full TTL), not kill the process on a transient 502.
//! Non-guarantees: auth UI, session MAC (P2); Zenoh put path is x0042 network worker.
//! client `world_jwks` soft/hard + unknown-kid cooldown: x0044 (parity with this module).
//! Fuzz: `host-server/fuzz` `room_token_verify` (x004c; feature `fuzzing`).
//!
//! Module layout (x0076, mechanical split of the former single `room_token.rs`):
//! `verify` (claims + verifier type), `jwks` (cache / refresh), `timing` (TTL math),
//! `http` (shared agent), `credential_chain` (auth -> host token -> attestation; still the
//! largest unit — further split is a follow-up), `seal_cache` (ManifestSeal),
//! `room_scene` (scene fetch/append/delete), `credential_worker`.
//!
//! [`RoomTokenVerifier`]: type + claim checks live in `verify`; JWKS cache fields are
//! `pub(super)` so `jwks` owns fetch / SWR / hard-stale / background kick impls.

mod auth_broker;
mod credential_chain;
mod credential_worker;
mod http;
mod http_pop_client;
mod jwks;
mod room_scene;
mod seal_cache;
mod timing;
mod verify;

pub use auth_broker::AuthBrokerInbox;
pub use credential_chain::{
    body_is_invalid_auth_token, default_auth_url, fetch_auth_session,
    fetch_auth_session_with_pipe_broker, fetch_host_attestation, fetch_host_token,
    is_invalid_auth_token_error, is_tos_reconsent_error, plan_credential_refresh,
    refresh_auth_session, AuthCredentialSource, AuthRejectedError, CredentialRefreshPlan,
    CredentialSoftDeadlines, HostAuthSession, HostCredentialChain, HostHttpAuthSnapshot,
    HostTokenBundle, SharedHostHttpAuth, WorldMtls,
};
pub use credential_worker::{
    build_manifest_from_scene, ensure_sealed_manifest, force_seal_retry,
    is_scene_resync_no_advance, refresh_shared_scene_from_world, seal_with_scene_resync,
    should_resync_scene_for_seal_err, spawn_credential_worker, write_snapshot_on_success,
    CredentialWorkerConfig, HostPublishSnapshot, SceneResyncNoAdvance, SEAL_SCENE_RESYNC_ATTEMPTS,
};
#[cfg(test)]
pub use room_scene::{append_local_scene_entry, remove_local_scene_entry};
pub use room_scene::{
    append_room_scene_entry, delete_room_scene_entry, fetch_room_scene,
    install_shared_scene_if_newer, save_overlay_to_canonical, RoomScene, SceneAssetTicketPatch,
    SceneComponentPropRecord, SceneComponentRecord, SceneCreatedNodePatch, SceneDuplicatePatch,
    SceneEntryMeta, SceneFieldPatch, SceneParentPatch, SceneSaveError, SceneSavePatches,
    SceneSpawnPatch,
};
pub use seal_cache::{
    classify_manifest_seal_failure, fetch_manifest_seal, seal_failure_kind, ManifestSealCache,
    ManifestSealFailure, ManifestSealRequestError,
};
pub use timing::{
    deadline_due, earliest_hard_expire, earliest_hard_expire_wall, hard_expire_deadline,
    hard_expire_deadline_wall, optional_deadline_due, publish_allowed_at, publish_allowed_dual,
    refresh_deadline, refresh_deadline_wall, wall_after, TOKEN_REFRESH_FRACTION,
};
pub use verify::{RoomClaims, RoomCnf, RoomTokenVerifier};
