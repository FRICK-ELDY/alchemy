//! Room lifecycle: Zenoh open/close, join, bus start, token refresh, Leave.
//!
//! Guarantees:
//! - Explicit Leave + Zenoh liveliness on join/logout (x0019); Intent TTL is host fallback
//! - `close_zenoh` uses `session.close()` (not Drop alone) so bus threads holding clones stop
//! - Access + Room Token auto-refresh at ~80% TTL while joined (x0021 P1-1); pending Intent
//!   session commit respects backoff; guest ≈15s `room_key_epoch` probe + AEAD-fail nudge
//!   (x007e; host seal cadence)
//! - Intent Ed25519 session minted before guest Room Token fetch so `cnf.spk` matches bind
//!   `session_pub` (x003e)
//! - `ensure_room_bus` idempotent via `room_bus_started`; spawn failure clears the flag
//! - Frame subscribe is exclusive (x00c5/x00c6): default Moore per-key ≤27 cell mainline
//!   (Room frame **not** subscribed; wire center follow + enter snapshot + exit prune).
//!   `ALCHEMY_ROOM_FRAME=1` opts into Room `…/frame` only
//! - Reopen after join when `mtls_reopen_pending`, session slot empty, **or** held session
//!   is already `is_closed()` (x0068 / #525 — closed Some must not skip open)
//! - While `room_bus_started`, soft refresh skips CSR and disk PEM rewrite (Token / epoch
//!   only). PEMs apply on next open / Leave→Join / `mtls_reopen` — mid-flight reopen is
//!   not done (full close orphans Intent → Presence TTL / liveliness Delete). NotAfter hang
//!   across a long live session is **not** guaranteed
//! - Epoch probe (~15s) uses `GET …/room_key_epoch` (x00d2). Same-epoch success skips
//!   `/tokens` (no `jti` churn / Presence reclaim). `/tokens` runs when epoch advances,
//!   soft-TTL / pending rotate is due, **or** the probe HTTP fails (soft-fail to legacy
//!   path; same policy as host credential worker).
//! - Join starts a mesh-remount worker: Manifest blake3 jobs → assets GET →
//!   `try_apply_world_remount` upsert per blake3 (x007d / #354 multi-GLB)
//! - In-flight remount after Leave / host-generation reset is discarded via
//!   `try_apply_world_remount` (generation + `wire_cap` + remounted/status under pending lock);
//!   Leave empty shell is not overwritten; stale remounted-set write-back cannot skip re-Join
//!
//! Non-guarantees: wire decode/verify (see `bus::*`), GPU buffer upload (surfaces poll
//! `pending_world_mesh`), mid-GET cancel of the HTTP request itself, GET failure retry for the
//! same blake3 within a session (sticky until Leave / re-Join), Steal, email verify UI,
//! Quest standalone.

use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_protocol::wire_aead::AeadKind;
#[allow(deprecated)]
use alchemy_protocol::CELL_FRAME_SUB_ENV;
use alchemy_protocol::{
    edit_key, frame_key, input_key, manifest_key, presence_key, room_frame_sub_enabled, Message,
    ROOM_FRAME_SUB_ENV,
};
use anyhow::{Context, Result};
use zenoh::Wait;

use crate::api::assets_fetch::{
    asset_uri_authority_allowed, load_auth_mesh, load_auth_mesh_for_asset_uri,
    try_place_read_for_mesh, AuthMeshLoad,
};
use crate::api::auth;
use crate::api::jwt_sub;
use crate::api::world_token;
use crate::bus::audio::spawn_audio_bus;
use crate::bus::edit::spawn_edit_commit_subscriber;
use crate::bus::frame::{spawn_cell_interest_subscriber, spawn_frame_subscriber};
use crate::bus::input::spawn_input_publisher;
use crate::bus::liveliness::declare_room_alive;
use crate::bus::manifest::spawn_manifest_subscriber;
use crate::bus::presence::spawn_presence_subscriber;
use crate::bus::wire::{client_time_ms, seal_zenoh_payload};
use crate::mesh::placeholder_error_mesh;
use crate::scene::{AssetStatusUpdate, MeshRemountJob, RemountedBlake3Update, SharedState};
use crate::sync::intent_session;

const TOKEN_REFRESH_POLL: Duration = Duration::from_secs(5);

/// Keep process env in sync for zenoh-connect helpers that still read `ZENOH_CONNECT`.
fn sync_zenoh_connect_env(endpoint: &str) {
    std::env::set_var("ZENOH_CONNECT", endpoint);
}

/// Spawn remount worker + room bus with `Some(blake3_tx)` (x007d / s-814).
/// Worker is started only when the bus actually starts (`Ok(true)`).
fn start_room_bus_with_remount(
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
                let place = try_place_read_for_mesh(&shared);
                let outcome =
                    load_auth_mesh(&shared.get_assets_url(), &hex, &access, place.as_deref());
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
                let place = try_place_read_for_mesh(&shared);
                let outcome =
                    load_auth_mesh_for_asset_uri(&assets_url, &uri, &access, place.as_deref());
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

/// Explicit close so bus threads stop even when another strong `Session` clone still exists.
///
/// Zenoh 1.x only auto-`close`s on `Drop` when `strong_counter == 1`. Leaving App's slot as
/// `None` alone is not enough if a spawn_* thread retained a clone (see presence historically).
pub fn close_zenoh(zenoh: &mut Option<zenoh::Session>) {
    if let Some(session) = zenoh.take() {
        if let Err(err) = session.close().wait() {
            log::warn!("zenoh session close failed: {err}");
        }
    }
}

/// Open using SharedState endpoint (not a stale boot-time env snapshot).
pub(crate) fn open_zenoh_for(shared: &SharedState) -> Result<zenoh::Session> {
    let endpoint = shared.get_zenoh_connect();
    sync_zenoh_connect_env(&endpoint);
    zenoh_connect::open_client(&endpoint)
}

/// Apply auth session + Room Token into SharedState (x0018 join).
/// x003e: mint Intent session first so Token `cnf.spk` matches bind `session_pub`.
///
/// Always joins as **guest** Room Token + guest mTLS CN (`alchemy-guest`). WAN ACL
/// only allows guest CN to put Intent / inventory keys; host CN is the host-server
/// process. Owner Inventory take-out uses guest+session; host accepts `sub ==
/// owner_sub` (x0098). [`install_host_inventory_token`] remains for compute-host
/// Intent `role=host` re-bind (non-owner takeover path).
///
/// `work_epoch` must match [`SharedState::auth_work_epoch`] at commit time so a
/// discarded Logout/Leave worker cannot install room state onto a newer session.
pub fn join_room_with_access(
    shared: &SharedState,
    access_token: &str,
    work_epoch: u64,
) -> Result<()> {
    let room_id = shared.get_room_id();
    let want_csr = zenoh_connect::should_request_world_mtls();
    log::info!(
        "join start room={} role=guest csr={}",
        room_id.as_ref(),
        want_csr
    );
    let session = intent_session::IntentSession::new();
    let session_pub_b64 = session.session_pub_b64();
    let (csr_pem, eph_key) = if want_csr {
        // CSR-only clock (#323): IntentSession keygen is excluded from this span.
        let csr_t0 = Instant::now();
        let eph = zenoh_connect::EphemeralMtlsIdentity::generate().context("ephemeral mTLS CSR")?;
        log::info!(
            "join CSR done room={} elapsed_ms={}",
            room_id.as_ref(),
            csr_t0.elapsed().as_millis()
        );
        (
            Some(eph.csr_pem.clone()),
            Some(eph.private_key_pem().to_string()),
        )
    } else {
        (None, None)
    };
    let world_url = shared.get_world_url();
    let guest = world_token::fetch_room_token(
        &world_url,
        room_id.as_ref(),
        access_token,
        &session_pub_b64,
        csr_pem.as_deref(),
        "guest",
    )
    .context("fetch guest Room Token")?;
    let local_sub = jwt_sub::sub_unverified(&guest.token)
        .context("read Room Token sub (unverified payload)")?;
    // Skip mTLS env rewrite if already superseded. Allocate still runs outside the
    // auth lock (HTTP); Leave→re-Join can race env PEMs — known; re-Join recovers.
    anyhow::ensure!(
        shared.auth_work_is_current(work_epoch),
        "join aborted: auth work superseded before mTLS"
    );
    let mtls_ready = zenoh_connect::apply_world_mtls_or_allocate(
        guest.mtls.as_ref().map(|m| m.client_cert_pem.as_str()),
        eph_key.as_deref(),
        &guest.wire_cap,
        "guest",
        &guest.allocation_token,
        guest
            .mtls
            .as_ref()
            .map(|m| m.expires_at.as_str())
            .filter(|s| !s.is_empty()),
    )
    .context("room mTLS (world or relay allocate)")?;
    // Allocate may have rewritten env; refuse auth commit if superseded mid-flight.
    anyhow::ensure!(
        shared.auth_work_is_current(work_epoch),
        "join aborted: auth work superseded after mTLS"
    );
    // Access check + apply_room + AEAD/wire under one auth lock so Logout cannot
    // interleave a clear between the check and commit.
    {
        let mut gate = shared
            .auth
            .lock()
            .map_err(|_| anyhow::anyhow!("auth lock poisoned"))?;
        anyhow::ensure!(
            gate.access_token.as_deref() == Some(access_token),
            "join aborted: access session no longer active"
        );
        anyhow::ensure!(
            shared.auth_work_is_current(work_epoch),
            "join aborted: auth work superseded"
        );
        gate.apply_room(
            guest.token,
            local_sub.clone(),
            guest.expires_in,
            guest.allow_p2p,
        );
        // Lock order: auth → intent_session → pending (same as generation commit).
        if let Ok(mut slot) = shared.intent_session.lock() {
            *slot = Some(session);
            shared
                .last_intent_seq
                .store(0, std::sync::atomic::Ordering::Release);
            shared.last_acked_intent_seq.store(
                crate::scene::ACKED_INTENT_SEQ_UNSET,
                std::sync::atomic::Ordering::Release,
            );
            if let Ok(mut pending) = shared.pending_intent_session.lock() {
                *pending = None;
            }
        }
        if let Ok(mut q) = shared.grab_release_commits.lock() {
            q.clear();
        }
        if let Ok(mut owned) = shared.owned_prediction.lock() {
            owned.reset_intent_seq_gate();
        }
        if let Ok(mut retry) = shared.pending_retry.lock() {
            *retry = None;
        }
        if let Ok(mut cap) = shared.wire_cap.lock() {
            *cap = Some(Arc::<str>::from(guest.wire_cap.as_str()));
        }
        // Fresh Join / Rejoin: commit live AEAD (clears KeyStale + pending).
        shared.commit_room_aead(guest.room_key, guest.room_key_epoch);
        if let Some(id) = mtls_ready.as_ref() {
            shared.mtls_reopen_pending.store(true, Ordering::SeqCst);
            log::info!(
                "guest mTLS ready cn={} role={} soft_ttl={}s (mtls_reopen_pending)",
                id.cn,
                id.role,
                id.expires_in
            );
        }
    }
    log::info!(
        "joined room={} sub={local_sub} expires_in={} wire_cap_len={}",
        shared.get_room_id(),
        guest.expires_in,
        guest.wire_cap.len()
    );
    Ok(())
}

/// Fetch compute-host `role=host` JWT into [`crate::api::auth::AuthGate::host_room_token`].
///
/// Does **not** change live guest Token / mTLS (no CSR). Used so Intent can re-bind
/// as `role=host` for non-owner compute hosts (x0081 Dual path). Owner take-out no
/// longer requires this slot (x0098). Call after a successful Host / Start / Rescue join.
pub fn install_host_inventory_token(shared: &SharedState, access_token: &str) -> Result<()> {
    let session_pub_b64 = {
        let Ok(slot) = shared.intent_session.lock() else {
            anyhow::bail!("intent_session lock poisoned");
        };
        let Some(session) = slot.as_ref() else {
            anyhow::bail!("host inventory Token requires live Intent session");
        };
        session.session_pub_b64()
    };
    let world_url = shared.get_world_url();
    let host = world_token::fetch_room_token(
        &world_url,
        shared.get_room_id().as_ref(),
        access_token,
        &session_pub_b64,
        /* csr_pem */ None,
        "host",
    )
    .context("fetch host Room Token for inventory")?;
    if crate::inventory::room_token_role_unverified(&host.token).as_deref() != Some("host") {
        anyhow::bail!("inventory host Token missing role=host");
    }
    let mut gate = shared
        .auth
        .lock()
        .map_err(|_| anyhow::anyhow!("auth lock poisoned"))?;
    anyhow::ensure!(
        gate.access_token.as_deref() == Some(access_token),
        "host inventory Token aborted: access session no longer active"
    );
    anyhow::ensure!(
        gate.room_token.is_some(),
        "host inventory Token aborted: not joined"
    );
    gate.set_host_room_token(Some(host.token));
    drop(gate);
    // Re-bind Intent with host JWT so SessionTable role=host (control plane x0081).
    if let Ok(mut slot) = shared.intent_session.lock() {
        if let Some(session) = slot.as_mut() {
            session.mark_bind_pending();
        }
    }
    log::info!(
        "installed host Room Token for inventory take-out / despawn (Intent re-bind pending)"
    );
    Ok(())
}

/// Start Zenoh room subscribers once `wire_cap` **and** `room_key` are known
/// (Worlds Join/Host via [`bind_room_after_join`]; x004e / x0069).
///
/// Idempotent via `room_bus_started`. On spawn failure the flag is cleared so retry works.
///
/// `blake3_tx`: remount worker sender (`Some` from bind). `None` still drains on a background
/// thread (tests / callers that do not remount).
pub(crate) fn ensure_room_bus(
    shared: &Arc<SharedState>,
    session: &zenoh::Session,
    blake3_tx: Option<mpsc::SyncSender<MeshRemountJob>>,
) -> Result<bool> {
    if shared
        .room_bus_started
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Ok(false);
    }
    let started = (|| -> Result<()> {
        let wire_cap = shared
            .wire_cap()
            .ok_or_else(|| anyhow::anyhow!("ensure_room_bus: wire_cap missing"))?;
        if shared.room_key().is_none() {
            anyhow::bail!("ensure_room_bus: room_key missing");
        }
        let room_id = shared.get_room_id();
        let manifest_key_expr = manifest_key(room_id.as_ref(), &wire_cap);
        let frame_key_expr = frame_key(room_id.as_ref(), &wire_cap);
        let input_key_expr = input_key(room_id.as_ref(), &wire_cap);
        let presence_key_expr = presence_key(room_id.as_ref(), &wire_cap);
        let edit_key_expr = edit_key(room_id.as_ref(), &wire_cap);
        let blake3_tx = match blake3_tx {
            Some(tx) => tx,
            None => {
                let (tx, rx) = mpsc::sync_channel::<MeshRemountJob>(1);
                thread::Builder::new()
                    .name("blake3-drain".into())
                    .spawn(move || while rx.recv().is_ok() {})
                    .ok();
                tx
            }
        };
        spawn_manifest_subscriber(
            session.clone(),
            manifest_key_expr,
            Arc::clone(shared),
            blake3_tx,
            Arc::clone(&shared.manifest_seal),
            Arc::clone(&shared.host_attest),
        )?;
        spawn_presence_subscriber(session.clone(), presence_key_expr, Arc::clone(shared))?;
        // x00c5: exclusive frame path (never Room+cell 併読). Default cell; ROOM opt-out.
        // `ALCHEMY_CELL_FRAME` is ignored for mode; warn so old scripts notice.
        #[allow(deprecated)]
        {
            if std::env::var_os(CELL_FRAME_SUB_ENV).is_some() {
                log::warn!(
                    "deprecated: {CELL_FRAME_SUB_ENV} is set but ignored for frame subscribe mode (x00c5); \
                     default is cell mainline; use {ROOM_FRAME_SUB_ENV}=1 for Room-only"
                );
            }
        }
        match frame_subscribe_mode(room_frame_sub_enabled()) {
            FrameSubscribeMode::CellMainline => {
                spawn_cell_interest_subscriber(
                    session.clone(),
                    room_id.as_ref().to_owned(),
                    wire_cap.to_string(),
                    Arc::clone(shared),
                )?;
                log::info!(
                    "cell Moore per-key mainline (default; Room frame not subscribed; gap/enter→Room snapshot; exit prune; {ROOM_FRAME_SUB_ENV}=1 for Room-only)"
                );
            }
            FrameSubscribeMode::Room => {
                spawn_frame_subscriber(session.clone(), frame_key_expr, Arc::clone(shared))?;
                log::info!("{ROOM_FRAME_SUB_ENV}=1: Room frame only (cell mainline opted out)");
            }
        }
        spawn_edit_commit_subscriber(session.clone(), edit_key_expr, Arc::clone(shared))?;
        spawn_input_publisher(session.clone(), input_key_expr, Arc::clone(shared))?;
        log::info!("room Zenoh bus started (wire_cap_len={})", wire_cap.len());
        Ok(())
    })();
    if let Err(err) = started {
        shared.room_bus_started.store(false, Ordering::SeqCst);
        return Err(err);
    }
    // Voice is optional: a failure (no audio device layer, Zenoh declare error) never fails the
    // room bus (x0151).
    if let Err(err) = spawn_audio_bus(session.clone(), Arc::clone(shared)) {
        log::warn!("voice bus not started: {err:#}");
    }
    // Friend answers feed the personal-space shield (voice gain + avatar fade); it ends with the
    // voice lifecycle, i.e. on Leave (x0152).
    if let Err(err) = crate::friend_refresh::spawn(Arc::clone(shared)) {
        log::warn!("friend refresh not started: {err:#}");
    }
    Ok(true)
}

/// After Home→Join / StartSession: apply mTLS via reopen if needed, then start room bus + liveliness.
///
/// Reopen when `mtls_reopen_pending` (fresh allocate), session slot empty, **or** held session
/// is already `is_closed()` (#525). Persisted `ZENOH_TLS_*` env alone must not reopen — that
/// orphans an already-attached bus.
///
/// On Err after consuming mTLS pending **or** entering with `Some(closed)`, restores
/// `mtls_reopen_pending` so desktop `poll_mtls_reopen` can retry even if `close_zenoh` left
/// the slot `None` (poll does not treat intentional Join-time `None` as dead).
pub fn bind_room_after_join(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
) -> Result<()> {
    // Consume pending up front; restore on Err so poll can retry (x0068 / #525).
    let mtls_pending = shared.mtls_reopen_pending.swap(false, Ordering::SeqCst);
    let closed_at_entry = zenoh.as_ref().is_some_and(zenoh::Session::is_closed);
    match bind_room_after_join_inner(shared, zenoh, mtls_pending) {
        Ok(()) => Ok(()),
        Err(err) => {
            if mtls_pending || closed_at_entry {
                shared.mtls_reopen_pending.store(true, Ordering::SeqCst);
            }
            Err(err)
        }
    }
}

fn bind_room_after_join_inner(
    shared: &Arc<SharedState>,
    zenoh: &mut Option<zenoh::Session>,
    mtls_pending: bool,
) -> Result<()> {
    // `Some(closed)` must reopen: mTLS refresh / host-generation close leaves a dead handle
    // that would otherwise keep `room_bus_started` true with no live subscribers (#525).
    let session_closed = zenoh.as_ref().is_some_and(zenoh::Session::is_closed);
    if mtls_pending || zenoh.is_none() || session_closed {
        // Match Leave / orphan path: always close before replace (not only Drop-on-overwrite).
        close_zenoh(zenoh);
        let session = open_zenoh_for(shared).context("zenoh open/reopen after join")?;
        *zenoh = Some(session);
        shared.room_bus_started.store(false, Ordering::SeqCst);
        log::info!(
            "zenoh session {} after join (mtls_pending={mtls_pending} was_closed={session_closed}) endpoint={}",
            if mtls_pending || session_closed {
                "reopened"
            } else {
                "opened"
            },
            shared.get_zenoh_connect()
        );
    }
    // Manifest GET / Presence need JWKS before the bus can Accept (#306). Boot soft-fail can
    // leave the cache empty; refresh here so cold-join GET is not discarded into the 5s put wait.
    // Failure is warn-only: bus still starts; fetch_manifest skips GET when cache stays empty.
    if let Err(err) = shared.world_jwks.refresh() {
        log::warn!("JWKS refresh before room bus: {err:#}");
    }
    let bus = {
        let session = zenoh
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("bind_room_after_join: no zenoh session"))?;
        start_room_bus_with_remount(shared, session)
    };
    if let Err(err) = bus {
        // Partial spawn_* may leave threads on this session; close() ends Weak recv/put.
        log::warn!("room bus spawn failed ({err:#}); closing session to clear orphans");
        close_zenoh(zenoh);
        shared.room_bus_started.store(false, Ordering::SeqCst);
        *zenoh = Some(open_zenoh_for(shared).context("zenoh reopen after bus spawn failure")?);
        let retry = {
            let session = zenoh
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("bind_room_after_join: no zenoh after reopen"))?;
            start_room_bus_with_remount(shared, session)
        };
        if let Err(retry_err) = retry {
            close_zenoh(zenoh);
            return Err(retry_err).context("room bus retry after reopen");
        }
    }
    let session = zenoh
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("bind_room_after_join: no zenoh session"))?;
    // Join / post-reopen declare: never retain. Session close already undeclared any prior
    // wire key; retain_previous=true here only dual-declared the same jti and risked Delete.
    // Room Token refresh rebind (input publisher) is the sole retain_previous=true path.
    declare_room_alive(shared, session, false).context("liveliness after join")?;
    Ok(())
}

/// Sleep until the next access/room/epoch-probe deadline, capped at [`TOKEN_REFRESH_POLL`].
/// Joined+pending wakes at `pending_retry` (backoff) or soon if unset — epoch probe is
/// ignored while pending so a past-due `probe_at` cannot pin the loop at 50ms.
fn token_refresh_wait(shared: &SharedState) -> Duration {
    let now = Instant::now();
    // pending_rotate suppresses `epoch_probe_due`; keep wait on the same gate.
    if shared.has_pending_intent_session_joined() {
        return match shared.pending_retry_not_before() {
            Some(t) if t > now => t
                .saturating_duration_since(now)
                .min(TOKEN_REFRESH_POLL)
                .max(Duration::from_millis(50)),
            _ => Duration::from_millis(50),
        };
    }
    let Ok(gate) = shared.auth.lock() else {
        return TOKEN_REFRESH_POLL;
    };
    let mut wait = TOKEN_REFRESH_POLL;
    for deadline in [gate.access_deadline, gate.room_deadline]
        .into_iter()
        .flatten()
    {
        if deadline <= now {
            return Duration::from_millis(50);
        }
        wait = wait.min(deadline.saturating_duration_since(now));
    }
    drop(gate);
    if let Ok(slot) = shared.room_key_epoch_probe_at.lock() {
        if let Some(t) = *slot {
            if t <= now {
                return Duration::from_millis(50);
            }
            wait = wait.min(t.saturating_duration_since(now));
        }
    }
    wait.max(Duration::from_millis(50))
}

/// Background access + Room Token refresh at ~80% TTL (x0021 P1-1).
pub(crate) fn spawn_token_refresh(shared: Arc<SharedState>) -> Result<()> {
    thread::Builder::new()
        .name("token-refresh".into())
        .spawn(move || {
            log::info!(
                "token refresh loop (poll cap {}s; due deadlines wake sooner)",
                TOKEN_REFRESH_POLL.as_secs()
            );
            loop {
                thread::sleep(token_refresh_wait(&shared));
                let now = Instant::now();

                let need_access = shared
                    .auth
                    .lock()
                    .ok()
                    .and_then(|g| g.access_deadline.map(|d| now >= d))
                    .unwrap_or(false);
                if need_access {
                    let refresh_token = shared
                        .auth
                        .lock()
                        .ok()
                        .and_then(|g| g.refresh_token.clone());
                    match refresh_token {
                        Some(rt) => match auth::refresh(&shared.get_auth_url(), &rt) {
                            Ok(session) => {
                                let rotated = session.refresh_token.clone();
                                // Release auth lock before IPC retry (timeouts can block seconds).
                                let push = if let Ok(mut gate) = shared.auth.lock() {
                                    gate.apply_auth_session(session);
                                    gate.access_token
                                        .clone()
                                        .zip(gate.access_expires_in_remaining())
                                } else {
                                    None
                                };
                                if let Some((tok, exp)) = push {
                                    shared.host_supervisor.push_access_token_retry(&tok, exp);
                                }
                                // x00cf: rotate vault secret; failure drops remember-me (session continues).
                                if let Some(new_rt) = rotated {
                                    crate::prefs::operator::sync_rotated_refresh(
                                        &new_rt,
                                        &crate::api::refresh_vault::OsRefreshVault,
                                    );
                                }
                                log::info!("access token refreshed");
                            }
                            Err(err) => {
                                log::warn!("access token refresh failed: {err:#}");
                                if let Ok(mut gate) = shared.auth.lock() {
                                    // Back off one poll interval to avoid tight failure loops.
                                    gate.access_deadline = Some(now + TOKEN_REFRESH_POLL);
                                }
                            }
                        },
                        None => {
                            // No refresh_token (e.g. silent env JWT): stop trying access refresh.
                            if let Ok(mut gate) = shared.auth.lock() {
                                gate.access_deadline = None;
                            }
                        }
                    }
                }

                shared.clear_pending_if_not_joined();

                let joined = shared
                    .auth
                    .lock()
                    .ok()
                    .map(|g| g.is_joined())
                    .unwrap_or(false);
                let pending_rotate = joined && shared.has_pending_intent_session_joined();
                let pending_due = pending_rotate
                    && shared
                        .pending_retry_not_before()
                        .map(|t| now >= t)
                        .unwrap_or(true);
                // Keep probe out of the past while pending so wait stays on pending_retry only.
                if pending_rotate && shared.room_key_epoch_probe_due(now) {
                    shared.schedule_room_key_epoch_probe(crate::scene::ROOM_KEY_EPOCH_PROBE);
                }
                let room_due = joined
                    && shared
                        .auth
                        .lock()
                        .ok()
                        .map(|g| g.room_deadline.map(|d| now >= d).unwrap_or(false))
                        .unwrap_or(false);
                // Epoch probe must not bypass pending Intent backoff (same as soft TTL).
                let epoch_probe_due =
                    joined && !pending_rotate && shared.room_key_epoch_probe_due(now);
                // pending backoff must not be bypassed by TTL; during backoff only live refresh.
                let need_room = pending_due || room_due || epoch_probe_due;
                if need_room {
                    // Past-due probe left scheduled → token_refresh_wait sticks at 50ms.
                    let rearm_epoch_probe_if_due = || {
                        if epoch_probe_due {
                            shared.schedule_room_key_epoch_probe(TOKEN_REFRESH_POLL);
                        }
                    };
                    // x00d2: epoch-only probe uses Room Token GET (no `/tokens` reissue).
                    if epoch_probe_due && !room_due && !pending_due {
                        let room_tok = shared
                            .auth
                            .lock()
                            .ok()
                            .and_then(|g| g.room_token.clone());
                        let Some(room_tok) = room_tok else {
                            shared.schedule_room_key_epoch_probe(TOKEN_REFRESH_POLL);
                            continue;
                        };
                        let world_url = shared.get_world_url();
                        match world_token::fetch_room_key_epoch(
                            &world_url,
                            shared.get_room_id().as_ref(),
                            &room_tok,
                        ) {
                            Ok(epoch)
                                if !shared.key_stale()
                                    && (epoch == shared.room_key_epoch()
                                        || shared.pending_room_aead_epoch() == Some(epoch)) =>
                            {
                                // x00d5: pending epoch already matches world — no /tokens flood.
                                shared.schedule_room_key_epoch_probe(
                                    crate::scene::ROOM_KEY_EPOCH_PROBE,
                                );
                                log::debug!(
                                    "room_key_epoch probe: unchanged epoch={epoch}; skip Token rotate"
                                );
                                continue;
                            }
                            Ok(epoch) => {
                                log::info!(
                                    "room_key_epoch probe: world epoch={epoch} live={}; refresh Token",
                                    shared.room_key_epoch()
                                );
                                // Fall through to `/tokens` with access JWT below.
                            }
                            Err(err) => {
                                log::warn!("room_key_epoch probe failed: {err:#}; try Token refresh");
                                // Fall through — soft-fail to legacy Token path.
                            }
                        }
                    }
                    let access = shared.auth.lock().ok().and_then(|g| {
                        if g.is_joined() {
                            g.access_token.clone()
                        } else {
                            None
                        }
                    });
                    let Some(access) = access else {
                        if pending_due {
                            shared.note_pending_token_failure();
                        } else if let Ok(mut gate) = shared.auth.lock() {
                            gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                        }
                        rearm_epoch_probe_if_due();
                        continue;
                    };
                    // Lock order for pub reads: auth → intent → pending (helpers).
                    // pending_due → pending key; else (TTL during backoff) → live key only.
                    let (session_pub_b64, for_pending) = if pending_due {
                        if let Some(b64) = shared.pending_session_pub_b64_if_joined() {
                            (b64, true)
                        } else if let Some(b64) = shared.live_session_pub_b64_if_joined() {
                            (b64, false)
                        } else {
                            if let Ok(mut gate) = shared.auth.lock() {
                                gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                            }
                            rearm_epoch_probe_if_due();
                            continue;
                        }
                    } else if let Some(b64) = shared.live_session_pub_b64_if_joined() {
                        (b64, false)
                    } else {
                        if let Ok(mut gate) = shared.auth.lock() {
                            gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                        }
                        rearm_epoch_probe_if_due();
                        continue;
                    };
                    // Guest refresh: re-issue Room Token. New CSR only when the bus is down —
                    // mid-flight PEM rewrite is unnecessary for epoch probes and can churn
                    // liveliness; soft-TTL PEMs apply on next open / Leave→Join (x0068).
                    let bus_up = shared.room_bus_started.load(Ordering::SeqCst);
                    let (csr_pem, eph_key) = if !bus_up && zenoh_connect::should_request_world_mtls()
                    {
                        match zenoh_connect::EphemeralMtlsIdentity::generate() {
                            Ok(eph) => (
                                Some(eph.csr_pem.clone()),
                                Some(eph.private_key_pem().to_string()),
                            ),
                            Err(err) => {
                                log::warn!("guest refresh CSR failed: {err:#}");
                                (None, None)
                            }
                        }
                    } else {
                        (None, None)
                    };
                    let world_url = shared.get_world_url();
                    let refresh_host_inventory = shared
                        .auth
                        .lock()
                        .ok()
                        .is_some_and(|g| g.host_room_token.is_some());
                    match world_token::fetch_room_token(
                        &world_url,
                        shared.get_room_id().as_ref(),
                        &access,
                        &session_pub_b64,
                        csr_pem.as_deref(),
                        "guest",
                    ) {
                        Ok(guest) => {
                            // Epoch probe only: same epoch → do not rotate Room Token jti /
                            // liveliness (was reclaiming Presence every ~15s).
                            let probe_only = epoch_probe_due && !room_due && !pending_due;
                            if probe_only
                                && guest.room_key_epoch == shared.room_key_epoch()
                                && !shared.key_stale()
                            {
                                let _ = shared.note_room_aead_from_refresh(
                                    guest.room_key,
                                    guest.room_key_epoch,
                                );
                                shared.schedule_room_key_epoch_probe(
                                    crate::scene::ROOM_KEY_EPOCH_PROBE,
                                );
                                log::debug!(
                                    "room_key_epoch probe: unchanged epoch={}; skip Token rotate",
                                    guest.room_key_epoch
                                );
                                continue;
                            }
                            // Live bus: skip disk PEM rewrite (CSR already omitted when bus_up).
                            // Soft/hard TTL PEMs apply on next open / Leave→Join / mtls_reopen.
                            if !bus_up {
                                match zenoh_connect::apply_world_mtls_or_allocate(
                                    guest.mtls.as_ref().map(|m| m.client_cert_pem.as_str()),
                                    eph_key.as_deref(),
                                    &guest.wire_cap,
                                    "guest",
                                    &guest.allocation_token,
                                    guest
                                        .mtls
                                        .as_ref()
                                        .map(|m| m.expires_at.as_str())
                                        .filter(|s| !s.is_empty()),
                                ) {
                                    Ok(Some(id)) => {
                                        shared
                                            .mtls_reopen_pending
                                            .store(true, Ordering::SeqCst);
                                        log::info!(
                                            "guest refresh mTLS cn={} soft_ttl={}s (mtls_reopen_pending)",
                                            id.cn,
                                            id.expires_in
                                        );
                                    }
                                    Ok(None) => {}
                                    Err(err) => {
                                        log::warn!("guest refresh mTLS update failed: {err:#}");
                                    }
                                }
                            }
                            let local_sub = match jwt_sub::sub_unverified(&guest.token) {
                                Ok(s) => s,
                                Err(err) => {
                                    log::warn!("Room Token refresh: bad sub: {err:#}");
                                    if for_pending {
                                        shared.note_pending_token_failure();
                                    } else if let Ok(mut gate) = shared.auth.lock() {
                                        gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                                    }
                                    rearm_epoch_probe_if_due();
                                    continue;
                                }
                            };
                            let applied = if for_pending {
                                shared.commit_pending_session_with_token(
                                    &session_pub_b64,
                                    guest,
                                    local_sub,
                                )
                            } else {
                                shared.apply_room_token_if_session_matches(
                                    &session_pub_b64,
                                    guest,
                                    local_sub,
                                )
                            };
                            if applied {
                                log::info!(
                                    "Room Token {} (pending_rotate={for_pending})",
                                    if for_pending {
                                        "committed for host generation"
                                    } else {
                                        "refreshed; session rebind + liveliness pending"
                                    }
                                );
                                if refresh_host_inventory {
                                    if let Err(err) =
                                        install_host_inventory_token(&shared, &access)
                                    {
                                        log::warn!(
                                            "host inventory Token refresh failed: {err:#}"
                                        );
                                        if let Ok(mut gate) = shared.auth.lock() {
                                            gate.set_host_room_token(None);
                                        }
                                    }
                                }
                            } else {
                                log::info!(
                                    "discard Room Token fetch (session_pub no longer expected; pending={for_pending})"
                                );
                                shared.clear_pending_if_not_joined();
                                if for_pending && shared.has_pending_intent_session_joined() {
                                    shared.note_pending_token_failure();
                                } else if !for_pending {
                                    shared.force_room_token_refresh_soon();
                                    rearm_epoch_probe_if_due();
                                }
                            }
                        }
                        Err(err) => {
                            log::warn!("Room Token refresh failed: {err:#}");
                            if for_pending {
                                shared.note_pending_token_failure();
                            } else {
                                if let Ok(mut gate) = shared.auth.lock() {
                                    gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                                }
                                rearm_epoch_probe_if_due();
                            }
                        }
                    }
                }
            }
        })
        .context("spawn token refresh")?;
    Ok(())
}

/// Explicit Leave put + liveliness undeclare + **`session.close()`** + local clear (x0019 / x0023).
///
/// Zenoh 1.x: `Drop` closes only when `strong_counter == 1`. Setting `*zenoh = None` alone does
/// not stop bus threads that retained a strong clone. `close().wait()` closes the peer; Subscriber
/// / Publisher use `WeakSession`, so `recv` ends and input put stops (Leave→Join must not double Intent).
pub fn leave_room(shared: &SharedState, zenoh: &mut Option<zenoh::Session>) {
    if let Some(session) = zenoh.as_ref() {
        let room_token = shared
            .auth
            .lock()
            .ok()
            .and_then(|g| g.host_room_token.clone().or_else(|| g.room_token.clone()));
        let leave_event = {
            let mut slot = shared.intent_session.lock().ok();
            slot.as_mut().and_then(|opt| {
                let sess = opt.as_mut()?;
                Some(sess.signed_intent(
                    room_token.as_deref(),
                    intent_session::IntentBody {
                        client_time_ms: client_time_ms(),
                        leave: true,
                        ..Default::default()
                    },
                ))
            })
        };
        if let Some(event) = leave_event {
            if let Some(wire_cap) = shared.wire_cap() {
                let key = input_key(shared.get_room_id().as_ref(), &wire_cap);
                match session.declare_publisher(key.clone()).wait() {
                    Ok(publisher) => {
                        match seal_zenoh_payload(shared, AeadKind::Input, &event.encode_to_vec()) {
                            Ok(env) => {
                                // x0077: Leave+token also consumes bind source bucket.
                                if let Err(err) =
                                    publisher.put(env).timestamp(session.new_timestamp()).wait()
                                {
                                    log::warn!("Leave InputEvent publish failed: {err}");
                                } else {
                                    log::info!("Leave InputEvent published on {key}");
                                }
                            }
                            Err(err) => log::warn!("Leave InputEvent AEAD seal failed: {err}"),
                        }
                    }
                    Err(err) => log::warn!("Leave publisher declare failed: {err}"),
                }
            } else {
                log::warn!("Leave InputEvent skipped: no wire_cap");
            }
        }
    }
    // Drop liveliness before session close so host sees Delete promptly.
    if let Ok(mut token) = shared.liveliness.lock() {
        *token = None;
    }
    if let Ok(mut prev) = shared.liveliness_prev.lock() {
        *prev = None;
    }
    close_zenoh(zenoh);
    shared.leave_room_local();
}

/// Which high-frequency frame subscriber [`ensure_room_bus`] starts (x00c5 exclusive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameSubscribeMode {
    /// Opt-out: Room `…/frame` only (`ALCHEMY_ROOM_FRAME=1`).
    Room,
    /// Default: interim `…/frame/cell/*` mainline; Room `…/frame` not subscribed.
    CellMainline,
}

/// Map `ALCHEMY_ROOM_FRAME` (parsed) to the exclusive frame subscribe mode (x00c5).
///
/// `true` → Room-only; `false` / unset → CellMainline.
pub(crate) fn frame_subscribe_mode(room_frame_enabled: bool) -> FrameSubscribeMode {
    if room_frame_enabled {
        FrameSubscribeMode::Room
    } else {
        FrameSubscribeMode::CellMainline
    }
}

#[cfg(test)]
mod tests {
    use super::{frame_subscribe_mode, FrameSubscribeMode};
    use alchemy_protocol::room_frame_sub_enabled_from;

    #[test]
    fn frame_subscribe_mode_defaults_to_cell_mainline() {
        assert!(!room_frame_sub_enabled_from(None));
        assert_eq!(
            frame_subscribe_mode(room_frame_sub_enabled_from(None)),
            FrameSubscribeMode::CellMainline
        );
        assert_eq!(
            frame_subscribe_mode(room_frame_sub_enabled_from(Some("0"))),
            FrameSubscribeMode::CellMainline
        );
    }

    #[test]
    fn frame_subscribe_mode_room_opt_out_is_exclusive() {
        assert_eq!(
            frame_subscribe_mode(room_frame_sub_enabled_from(Some("1"))),
            FrameSubscribeMode::Room
        );
        assert_eq!(
            frame_subscribe_mode(room_frame_sub_enabled_from(Some("true"))),
            FrameSubscribeMode::Room
        );
        // XOR: enabling Room never selects CellMainline in the same mode.
        assert_ne!(frame_subscribe_mode(true), FrameSubscribeMode::CellMainline);
    }
}
