//! SceneManifest trust gate, cold-join GET, and Zenoh subscriber loop.

use std::collections::HashSet;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_client_trust::{
    process_manifest_plaintext, DiscardReason, HostAttestationVerifier, ManifestSealVerifier,
    TrustOutcome, TrustWatermarks,
};
use alchemy_protocol::manifest_key;
use alchemy_protocol::wire_aead::AeadKind;
use anyhow::{Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::apply::apply_accepted_manifest;
use crate::bus::wire::open_zenoh_payload;
use crate::bus::GATE_LOG_INTERVAL;
use crate::scene::{MeshRemountJob, SharedState};

/// Cap cold-join Manifest GET so missing queryable (old host / boot) cannot stall put drain
/// past the 5s republish assist (#306). Zenoh default `queries_default_timeout` is 10s.
pub(super) const MANIFEST_GET_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(super) struct ManifestGateCounters {
    pub(super) dropped_identity: u64,
    pub(super) dropped_seal: u64,
    pub(super) dropped_attest: u64,
    pub(super) dropped_gen_rev: u64,
    pub(super) dropped_decode: u64,
    pub(super) dropped_limits: u64,
    pub(super) dropped_aead: u64,
}

impl ManifestGateCounters {
    pub(super) fn note_discard(&mut self, reason: DiscardReason) {
        match reason {
            DiscardReason::Aead => self.dropped_aead += 1,
            DiscardReason::Limits => self.dropped_limits += 1,
            DiscardReason::Decode => self.dropped_decode += 1,
            DiscardReason::Identity => self.dropped_identity += 1,
            DiscardReason::Seal => self.dropped_seal += 1,
            DiscardReason::Attest => self.dropped_attest += 1,
            DiscardReason::GenRev => self.dropped_gen_rev += 1,
        }
    }

    pub(super) fn total(&self) -> u64 {
        self.dropped_identity
            + self.dropped_seal
            + self.dropped_attest
            + self.dropped_gen_rev
            + self.dropped_decode
            + self.dropped_limits
            + self.dropped_aead
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Open + trust-gate one sealed Manifest envelope (put or GET reply).
///
/// On Accept: updates `host_pub` / gen-rev watermarks, commits pending AEAD epoch, applies
/// entries / remount / optional snapshot. Returns whether Accept happened.
#[allow(clippy::too_many_arguments)]
fn ingest_manifest_envelope(
    session: &zenoh::Session,
    shared: &SharedState,
    seal: &ManifestSealVerifier,
    attest: &HostAttestationVerifier,
    blake3_tx: &mpsc::SyncSender<MeshRemountJob>,
    bytes: &ZBytes,
    last_sent_blake3s: &mut HashSet<String>,
    snapshot_ok: &mut bool,
    counters: &mut ManifestGateCounters,
) -> bool {
    let (payload, opened_epoch) = match open_zenoh_payload(shared, AeadKind::Manifest, bytes) {
        Ok(pair) => pair,
        Err(err) => {
            counters.dropped_aead += 1;
            log::warn!("drop SceneManifest: AEAD: {err}");
            return false;
        }
    };
    // Hold host_pub + gen-rev locks across gate+apply (x003a / x0070).
    let (generation_changed, manifest, accepted_seal) =
        match (shared.host_pub.lock(), shared.manifest_gen_rev.lock()) {
            (Ok(mut host_slot), Ok(mut gen_slot)) => {
                let mut watermarks = TrustWatermarks {
                    host_pub: host_slot.clone(),
                    manifest_gen_rev: *gen_slot,
                    last_world_seal: None,
                };
                let outcome = process_manifest_plaintext(
                    payload.as_ref(),
                    shared.get_room_id().as_ref(),
                    &mut watermarks,
                    seal,
                    attest,
                );
                match outcome {
                    TrustOutcome::Discard { reason, detail } => {
                        if reason == DiscardReason::Aead {
                            // AEAD is opened before this gate; Aead here is a bug.
                            log::error!("bug: AEAD discard after open_zenoh_payload: {detail}");
                        }
                        counters.note_discard(reason);
                        log::warn!("drop SceneManifest: {reason:?}: {detail}");
                        return false;
                    }
                    TrustOutcome::Accept {
                        generation_changed,
                        manifest,
                    } => {
                        *host_slot = watermarks.host_pub;
                        *gen_slot = watermarks.manifest_gen_rev;
                        if generation_changed {
                            // Raised while the watermark lock is held, lowered by
                            // `reset_for_host_generation`: voice must not arm in between (x0151).
                            shared
                                .host_rotation_in_flight
                                .store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                        // x007a: always log Accept; room_jti=missing if token not ready yet.
                        let room_jti = shared
                            .auth
                            .lock()
                            .ok()
                            .and_then(|g| g.room_token.clone())
                            .and_then(|tok| {
                                crate::api::jwt_sub::sub_jti_unverified(&tok)
                                    .ok()
                                    .map(|(_, j)| j)
                            });
                        let jti_label = room_jti.as_deref().unwrap_or("missing");
                        match *gen_slot {
                            Some(gr) => log::info!(
                                "manifest accept: room_jti={jti_label} gen={} rev={}",
                                gr.host_generation,
                                gr.revision
                            ),
                            None => log::info!("manifest accept: room_jti={jti_label}"),
                        }
                        shared.note_host_alive();
                        (generation_changed, manifest, watermarks.last_world_seal)
                    }
                }
            }
            _ => {
                log::error!("host_pub/manifest_gen_rev lock poisoned; skip Manifest apply");
                return false;
            }
        };
    // x00d5: after releasing host_pub/gen-rev (avoid lock order vs leave_room_local).
    let _ = shared.try_commit_pending_room_aead(opened_epoch);
    apply_accepted_manifest(
        session,
        shared,
        blake3_tx,
        &manifest,
        accepted_seal,
        generation_changed,
        last_sent_blake3s,
        snapshot_ok,
    );
    // s-828: if Presence arrived before Manifest attested `host_pub`, verify and apply it
    // immediately so `local_user_root` does not wait for the next 5s PRESENCE_REPUBLISH.
    crate::bus::presence::drain_pending_presence(shared);
    true
}

/// Cold-join GET on `…/manifest` (#306). Returns true when a reply was Accepted.
///
/// Single-shot with [`MANIFEST_GET_TIMEOUT`]; first Accept stops further replies (no multi
/// snapshot). Failure → immediate put fallback (does not retry).
#[allow(clippy::too_many_arguments)]
fn fetch_manifest(
    session: &zenoh::Session,
    shared: &SharedState,
    seal: &ManifestSealVerifier,
    attest: &HostAttestationVerifier,
    blake3_tx: &mpsc::SyncSender<MeshRemountJob>,
    last_sent_blake3s: &mut HashSet<String>,
    snapshot_ok: &mut bool,
    counters: &mut ManifestGateCounters,
) -> bool {
    if !shared.world_jwks.has_usable_keys() {
        log::warn!(
            "manifest GET skipped: JWKS empty or hard-stale; waiting for put (JoinAssist / republish)"
        );
        return false;
    }
    let Some(cap) = shared.wire_cap() else {
        log::warn!("manifest get skipped: wire_cap missing");
        return false;
    };
    let key = manifest_key(shared.get_room_id().as_ref(), &cap);
    let mut accepted = false;
    match session.get(&key).timeout(MANIFEST_GET_TIMEOUT).wait() {
        Ok(receiver) => {
            while let Ok(reply) = receiver.recv() {
                match reply.result() {
                    Ok(sample) => {
                        let bytes: ZBytes = sample.payload().clone();
                        if ingest_manifest_envelope(
                            session,
                            shared,
                            seal,
                            attest,
                            blake3_tx,
                            &bytes,
                            last_sent_blake3s,
                            snapshot_ok,
                            counters,
                        ) {
                            accepted = true;
                            log::info!("manifest applied from GET {key}");
                            // Storage + queryable can both reply; one Accept is enough.
                            break;
                        }
                    }
                    Err(err) => log::warn!("manifest reply err: {err}"),
                }
            }
        }
        Err(err) => log::warn!("manifest get failed: {err}"),
    }
    if !accepted {
        log::warn!(
            "manifest GET not applied (timeout {}ms / no Accept); waiting for put (JoinAssist / republish)",
            MANIFEST_GET_TIMEOUT.as_millis()
        );
    }
    accepted
}

fn log_manifest_gate(prefix: &str, counters: &ManifestGateCounters) {
    if counters.total() == 0 {
        return;
    }
    log::info!(
        "{prefix}: dropped_identity={} dropped_seal={} dropped_attest={} dropped_gen_rev={} dropped_decode={} dropped_limits={} dropped_aead={}",
        counters.dropped_identity,
        counters.dropped_seal,
        counters.dropped_attest,
        counters.dropped_gen_rev,
        counters.dropped_decode,
        counters.dropped_limits,
        counters.dropped_aead
    );
}

pub(crate) fn spawn_manifest_subscriber(
    session: zenoh::Session,
    key: String,
    shared: Arc<SharedState>,
    // Remount job sender (legacy blake3, StaticMesh URI, or no-mesh clear).
    blake3_tx: mpsc::SyncSender<MeshRemountJob>,
    seal: Arc<ManifestSealVerifier>,
    attest: Arc<HostAttestationVerifier>,
) -> Result<()> {
    let subscriber = session
        .declare_subscriber(key.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_subscriber manifest failed: {e}"))?;

    thread::Builder::new()
        .name("zenoh-manifest".into())
        .spawn(move || {
            log::info!("subscribed to {key}");
            // Distinct blake3 hexes pushed to remount worker; re-send only new hexes (#354).
            let mut last_sent_blake3s: HashSet<String> = HashSet::new();
            // `true` only after a successful snapshot apply for the current `host_pub`.
            let mut snapshot_ok = false;
            let mut counters = ManifestGateCounters::default();

            // #306: short-timeout pull so host_pub is not gated on the next put.
            // Must not use Zenoh's 10s default — that would block put drain longer than
            // MANIFEST_REPUBLISH when the queryable is absent (old host / boot).
            let _ = fetch_manifest(
                &session,
                &shared,
                seal.as_ref(),
                attest.as_ref(),
                &blake3_tx,
                &mut last_sent_blake3s,
                &mut snapshot_ok,
                &mut counters,
            );
            // Cold GET may be the only traffic for seconds; flush drops before put wait.
            log_manifest_gate("manifest gate (cold GET)", &counters);
            counters.reset();
            let mut last_gate_log = Instant::now();

            while let Ok(sample) = subscriber.recv() {
                // x003b: early drops must still reach the interval aggregate log below.
                let bytes: ZBytes = sample.payload().clone();
                let _ = ingest_manifest_envelope(
                    &session,
                    &shared,
                    seal.as_ref(),
                    attest.as_ref(),
                    &blake3_tx,
                    &bytes,
                    &mut last_sent_blake3s,
                    &mut snapshot_ok,
                    &mut counters,
                );
                if last_gate_log.elapsed() >= GATE_LOG_INTERVAL {
                    log_manifest_gate("manifest gate (last ~5s)", &counters);
                    counters.reset();
                    last_gate_log = Instant::now();
                }
            }
        })
        .context("spawn manifest thread")?;
    Ok(())
}
