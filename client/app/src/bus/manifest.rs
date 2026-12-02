//! SceneManifest subscriber + cold-join GET (x0026 seal + x0025 attestation, x0027 classification).
//!
//! Guarantees:
//! - Manifest `world_seal` + `host_attestation` verified via world JWKS before adopting `host_pub`
//! - `(host_generation, revision)` monotonic gate; regression → discard (x003a)
//! - Verify / decode / limits / AEAD failure → discard and keep joined; leave only on explicit
//!   Leave (x0038)
//! - PROTOCOL_PIN mismatch rejects apply (x0023 / x0038 discard)
//! - Entries drive mesh blake3 / Grab flags / box half-extents (x0027); mesh blake3 is sent to the
//!   remount channel **before** snapshot GET (x003c / x007d); new hex re-sends, same hex skips;
//!   `last_blake3_hex` advances only after a successful remount `try_send`
//! - Accepted `world_seal` is stored for PlaceRead (x006c)
//! - Cold join: after subscribe, one `…/manifest` GET (#306) so `host_pub` does not wait on
//!   JoinAssist / 5s republish. Zenoh's 10s `queries_default_timeout` is **not** used — GET is
//!   capped at [`MANIFEST_GET_TIMEOUT`] (≤500ms) before put fallback; Accept also stops replies.
//!   Follow-on snapshot get uses the same short timeout so cold-join stays bounded.
//! - Vacant EntityPose TRS seed from Manifest only while Frame/snapshot pose authority is absent
//!   (`last_frame_tick` is `None`), **or** on the Accept that advances `host_generation`
//!   (`force_vacant_trs_seed`) so Intent RTT inside `reset_for_host_generation` cannot let a
//!   racing Frame suppress author-TRS bootstrap. After ordinary pose authority, Vacant entries
//!   stay empty so AOI-pruned entities do not resurrect at author TRS on Manifest republish (#356).
//!   Occupied entries still take tint only (x002c).
//!
//! Non-guarantees: assets download / GPU upload (see `assets_fetch` / `SceneGpu::replace_world_mesh`);
//! reliable delivery of Manifest puts alone; remount channel Full eventually recovers on a later put
//! with a different hex (same hex retries after Full because `last_blake3_hex` was not updated);
//! GET success while host credential-gated or queryable not yet declared; GET retries;
//! zero-block put drain (GET/snapshot still run serially for ≤ timeout before the recv loop);
//! mid-session Vacant seed for brand-new scene ids (live pose arrives via Frame / Interest snapshot).

use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_client_trust::{
    process_manifest_plaintext, DiscardReason, HostAttestationVerifier, ManifestSealVerifier,
    TrustOutcome, TrustWatermarks,
};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::{
    manifest_key, scene_entry_quat_xyzw, scene_entry_scale, SceneEntry, SceneManifest,
};
use alchemy_shared_sim::{scene_entry_color_rgba, ManifestIndex};
use anyhow::{Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::frame::fetch_snapshot;
use super::wire::open_zenoh_payload;
use super::GATE_LOG_INTERVAL;
use crate::scene::{EntityPose, SharedState, WorldView};

#[derive(Default)]
struct ManifestGateCounters {
    dropped_identity: u64,
    dropped_seal: u64,
    dropped_attest: u64,
    dropped_gen_rev: u64,
    dropped_decode: u64,
    dropped_limits: u64,
    dropped_aead: u64,
}

impl ManifestGateCounters {
    fn note_discard(&mut self, reason: DiscardReason) {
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

    fn total(&self) -> u64 {
        self.dropped_identity
            + self.dropped_seal
            + self.dropped_attest
            + self.dropped_gen_rev
            + self.dropped_decode
            + self.dropped_limits
            + self.dropped_aead
    }

    fn reset(&mut self) {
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
    blake3_tx: &mpsc::SyncSender<Result<String, String>>,
    bytes: &ZBytes,
    last_blake3_hex: &mut Option<String>,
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
                        // x007a: always log Accept; room_jti=missing if token not ready yet.
                        let room_jti = shared
                            .auth
                            .lock()
                            .ok()
                            .and_then(|g| g.room_token.clone())
                            .and_then(|tok| {
                                crate::jwt_sub::sub_jti_unverified(&tok)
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
        last_blake3_hex,
        snapshot_ok,
    );
    true
}

#[allow(clippy::too_many_arguments)]
fn apply_accepted_manifest(
    session: &zenoh::Session,
    shared: &SharedState,
    blake3_tx: &mpsc::SyncSender<Result<String, String>>,
    manifest: &SceneManifest,
    accepted_seal: Option<String>,
    generation_changed: bool,
    last_blake3_hex: &mut Option<String>,
    snapshot_ok: &mut bool,
) {
    if generation_changed {
        log::info!(
            "SceneManifest host_generation advanced to {}; reset world + renew Intent session",
            manifest.host_generation
        );
        shared.reset_for_host_generation();
        *snapshot_ok = false;
        *last_blake3_hex = None;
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
    let mut mesh_blake3: Option<String> = None;
    if let Some(mid) = index.mesh_entity_id {
        if let Some(entry) = manifest.entries.iter().find(|e| e.entity_id == mid) {
            if entry.half_extent > 0.0 {
                log::warn!(
                    "scene entry {} has blake3 + half_extent; mesh wins (box ignored)",
                    entry.entity_id
                );
            }
            mesh_blake3 = Some(entry.blake3.clone());
        }
    }
    // x006e put-back list: 64 ascii-hex blake3 only (CAS key).
    // shared-sim treats any non-empty blake3 as Mesh; short/non-hex
    // hashes may still draw but are intentionally omitted here.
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
    shared.set_scene_meshes(scene_meshes);
    if let Ok(mut world) = shared.world.lock() {
        // `generation_changed` forces Vacant seed even if a Frame Applied during the unlocked
        // Intent window inside `reset_for_host_generation` (last_frame_tick may already be Some).
        apply_manifest_entity_poses(&mut world, &manifest.entries, generation_changed);
    }
    shared.apply_manifest_defs(index.grabbable, index.half_extents, mesh_id);
    let msg = match &mesh_blake3 {
        Some(hex) => Ok(hex.clone()),
        None => Err("SceneManifest has no mesh entity blake3".to_string()),
    };
    let should_send = match (&msg, &last_blake3_hex) {
        (Ok(hex), Some(prev)) if prev == hex => false,
        (Ok(_), _) => true,
        (Err(_), None) => true, // First Manifest without mesh — notify remount once.
        (Err(_), Some(_)) => false,
    };
    if should_send {
        // Update last_blake3_hex only after try_send succeeds so Full/Disconnected
        // does not permanently suppress remount for this hex (x007d).
        let mark = match &msg {
            Ok(hex) => Some(hex.clone()),
            Err(_) => Some(String::new()),
        };
        match blake3_tx.try_send(msg) {
            Ok(()) => *last_blake3_hex = mark,
            Err(err) => {
                log::warn!("Manifest mesh blake3 remount channel full/closed: {err}")
            }
        }
    }
    if !*snapshot_ok {
        if let Some(cap) = shared.wire_cap() {
            *snapshot_ok = fetch_snapshot(session, shared.get_room_id().as_ref(), &cap, shared);
        }
    }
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
fn apply_manifest_entity_poses(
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

/// Cap cold-join Manifest GET so missing queryable (old host / boot) cannot stall put drain
/// past the 5s republish assist (#306). Zenoh default `queries_default_timeout` is 10s.
const MANIFEST_GET_TIMEOUT: Duration = Duration::from_millis(500);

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
    blake3_tx: &mpsc::SyncSender<Result<String, String>>,
    last_blake3_hex: &mut Option<String>,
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
                            last_blake3_hex,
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
    // Ok(hex) = mesh blake3; Err(reason) = sealed Manifest applied but no mesh blake3.
    blake3_tx: mpsc::SyncSender<Result<String, String>>,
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
            // Last blake3 hex pushed to remount worker; re-send only when hex changes (x007d).
            let mut last_blake3_hex: Option<String> = None;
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
                &mut last_blake3_hex,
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
                    &mut last_blake3_hex,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_counters_note_and_reset() {
        let mut c = ManifestGateCounters::default();
        c.note_discard(DiscardReason::Seal);
        c.note_discard(DiscardReason::Attest);
        c.note_discard(DiscardReason::Aead);
        assert_eq!(c.total(), 3);
        assert_eq!(c.dropped_seal, 1);
        assert_eq!(c.dropped_attest, 1);
        assert_eq!(c.dropped_aead, 1);
        c.reset();
        assert_eq!(c.total(), 0);
    }

    #[test]
    fn manifest_get_timeout_under_default_query_timeout() {
        // Zenoh queries_default_timeout is 10s; cold GET must stay well under republish (5s).
        assert!(MANIFEST_GET_TIMEOUT < Duration::from_secs(5));
        assert_eq!(MANIFEST_GET_TIMEOUT, Duration::from_millis(500));
    }

    fn author_coin_entry() -> SceneEntry {
        SceneEntry {
            entity_id: 1,
            x: 0.0,
            y: 5.0,
            z: 0.0,
            a: 1.0,
            r: 1.0,
            g: 0.8,
            b: 0.2,
            ..Default::default()
        }
    }

    #[test]
    fn vacant_seeds_author_trs_before_pose_authority() {
        let mut world = WorldView::default();
        assert!(world.last_frame_tick.is_none());
        apply_manifest_entity_poses(&mut world, &[author_coin_entry()], false);
        let pose = world.entities.get(&1).expect("cold Vacant must seed");
        assert_eq!((pose.x, pose.y, pose.z), (0.0, 5.0, 0.0));
    }

    #[test]
    fn vacant_skips_author_trs_after_aoi_prune_when_pose_authority() {
        // #356: AOI prune cleared the live far pose; Manifest author TRS must not ghost-insert.
        let mut world = WorldView {
            last_frame_tick: Some(42),
            ..Default::default()
        };
        assert!(world.entities.is_empty());
        apply_manifest_entity_poses(&mut world, &[author_coin_entry()], false);
        assert!(
            !world.entities.contains_key(&1),
            "pose authority established → Vacant must stay empty"
        );
    }

    #[test]
    fn host_generation_force_seeds_vacant_despite_raced_frame_tick() {
        // generation Accept: Intent RTT unlocked world; Frame may set last_frame_tick before
        // Manifest pose apply — still seed Vacant ids missing from that Frame.
        let mut world = WorldView {
            last_frame_tick: Some(99),
            ..Default::default()
        };
        apply_manifest_entity_poses(&mut world, &[author_coin_entry()], true);
        let pose = world
            .entities
            .get(&1)
            .expect("force_vacant_trs_seed must bootstrap Vacant");
        assert_eq!((pose.x, pose.y, pose.z), (0.0, 5.0, 0.0));
    }

    #[test]
    fn occupied_tint_only_keeps_live_pose() {
        let mut world = WorldView {
            last_frame_tick: Some(7),
            ..Default::default()
        };
        world.entities.insert(
            1,
            EntityPose {
                x: 105.19,
                y: 0.25,
                z: 52.60,
                r: 0.1,
                g: 0.1,
                b: 0.1,
                a: 1.0,
                ..Default::default()
            },
        );
        apply_manifest_entity_poses(&mut world, &[author_coin_entry()], false);
        let pose = world.entities.get(&1).expect("Occupied stays");
        assert_eq!((pose.x, pose.y, pose.z), (105.19, 0.25, 52.60));
        assert_eq!((pose.r, pose.g, pose.b, pose.a), (1.0, 0.8, 0.2, 1.0));
    }
}
