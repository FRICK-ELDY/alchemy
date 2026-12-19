//! SceneManifest subscriber + cold-join GET (x0026 seal + x0025 attestation, x0027 classification).
//!
//! Guarantees:
//! - Manifest `world_seal` + `host_attestation` verified via world JWKS before adopting `host_pub`
//! - `(host_generation, revision)` monotonic gate; regression → discard (x003a)
//! - Verify / decode / limits / AEAD failure → discard and keep joined; leave only on explicit
//!   Leave (x0038)
//! - PROTOCOL_PIN mismatch rejects apply (x0023 / x0038 discard)
//! - Entries drive mesh blake3 / Grab flags / box half-extents (x0027); **distinct** mesh blake3s
//!   are sent to the remount channel **before** snapshot GET (x003c / x007d / #354); new hexes
//!   re-send, already-sent hexes skip; `last_sent_blake3s` advances only after a successful
//!   remount `try_send` per hex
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
//! Non-guarantees: assets download / GPU upload (see `api::assets_fetch` / `SceneGpu::apply_world_mesh_state`);
//! reliable delivery of Manifest puts alone; remount channel Full eventually recovers on a later put
//! (unsent hexes retry because they were not inserted into `last_sent_blake3s`);
//! GET success while host credential-gated or queryable not yet declared; GET retries;
//! zero-block put drain (GET/snapshot still run serially for ≤ timeout before the recv loop);
//! mid-session Vacant seed for brand-new scene ids (live pose arrives via Frame / Interest snapshot).

use std::collections::HashSet;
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
use crate::scene::{EntityPose, MeshRemountJob, SharedState, WorldView};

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

/// Enqueue remount jobs for distinct legacy Manifest blake3s not yet in `last_sent` (#354 / s-814).
///
/// `StaticMesh` URIs are enqueued exclusively via `SharedState::enqueue_static_mesh_remounts_from_store`
/// (single source of truth; avoids double-submission and respects sticky failure semantics).
/// No-mesh `ClearMeshes` is sent once only when **both** legacy `scene_meshes` and component
/// `StaticMesh` references (`has_static_meshes`) are absent.
fn enqueue_mesh_remount_jobs(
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
fn apply_accepted_manifest(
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
    if let Ok(mut world) = shared.world.lock() {
        // `generation_changed` forces Vacant seed even if a Frame Applied during the unlocked
        // Intent window inside `reset_for_host_generation` (last_frame_tick may already be Some).
        apply_manifest_entity_poses(&mut world, &manifest.entries, generation_changed);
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
    fn enqueue_sends_distinct_blake3s_once() {
        let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(8);
        let mut last = HashSet::new();
        let hex_a = "a".repeat(64);
        let hex_b = "b".repeat(64);
        let meshes = vec![
            (1u32, hex_a.clone()),
            (100u32, hex_b.clone()),
            (101u32, hex_a.clone()), // duplicate blake3
        ];
        enqueue_mesh_remount_jobs(&tx, &meshes, false, &mut last);
        let mut got: Vec<String> = rx
            .try_iter()
            .filter_map(|r| match r {
                MeshRemountJob::LegacyBlake3(h) => Some(h),
                _ => None,
            })
            .collect();
        got.sort();
        assert_eq!(got, {
            let mut e = vec![hex_a.clone(), hex_b.clone()];
            e.sort();
            e
        });
        assert_eq!(last.len(), 2);
        // Second apply with same set: no new sends.
        enqueue_mesh_remount_jobs(&tx, &meshes, false, &mut last);
        assert!(rx.try_iter().next().is_none());
    }

    #[test]
    fn enqueue_no_mesh_sends_err_once_then_skips() {
        let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(4);
        let mut last = HashSet::new();
        enqueue_mesh_remount_jobs(&tx, &[], false, &mut last);
        let msg = rx.try_recv().expect("no-mesh ClearMeshes");
        assert!(matches!(msg, MeshRemountJob::ClearMeshes(_)));
        assert!(last.contains(""));
        enqueue_mesh_remount_jobs(&tx, &[], false, &mut last);
        assert!(rx.try_iter().next().is_none());
    }

    #[test]
    fn enqueue_static_mesh_only_does_not_clear_and_does_not_duplicate_static_jobs() {
        let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(4);
        let mut last = HashSet::new();
        // When only StaticMesh components exist, manifest enqueue must neither emit ClearMeshes
        // nor duplicate StaticMeshUri jobs (SharedState::enqueue_static_mesh_remounts_from_store is SSoT).
        enqueue_mesh_remount_jobs(&tx, &[], true, &mut last);
        assert!(rx.try_iter().next().is_none());
    }

    #[test]
    fn enqueue_no_mesh_clears_prior_hexes_so_same_blake3_resends() {
        let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(4);
        let mut last = HashSet::new();
        let hex = "d".repeat(64);
        enqueue_mesh_remount_jobs(&tx, &[(1, hex.clone())], false, &mut last);
        assert_eq!(
            rx.try_recv().expect("hex"),
            MeshRemountJob::LegacyBlake3(hex.clone())
        );
        enqueue_mesh_remount_jobs(&tx, &[], false, &mut last);
        assert!(matches!(
            rx.try_recv().expect("clear"),
            MeshRemountJob::ClearMeshes(_)
        ));
        assert_eq!(last, HashSet::from([String::new()]));
        // Same blake3 returns after remounted was cleared with the ClearMeshes path.
        enqueue_mesh_remount_jobs(&tx, &[(1, hex.clone())], false, &mut last);
        assert_eq!(
            rx.try_recv().expect("resend"),
            MeshRemountJob::LegacyBlake3(hex)
        );
    }

    #[test]
    fn enqueue_generation_clear_resends() {
        let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(4);
        let mut last = HashSet::new();
        let hex = "c".repeat(64);
        enqueue_mesh_remount_jobs(&tx, &[(1, hex.clone())], false, &mut last);
        assert_eq!(
            rx.try_recv().expect("first"),
            MeshRemountJob::LegacyBlake3(hex.clone())
        );
        last.clear(); // host_generation advanced
        enqueue_mesh_remount_jobs(&tx, &[(1, hex.clone())], false, &mut last);
        assert_eq!(
            rx.try_recv().expect("resend"),
            MeshRemountJob::LegacyBlake3(hex)
        );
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
