//! Zenoh queryables (`…/manifest`, `…/snapshot`, `…/edit_log`, `…/sim_state`).
//!
//! Guarantees: every queryable checks `HostPublishSnapshot` hard-expiry fail-closed and
//! seals replies with Room AEAD; snapshot applies soft rate limiting and tip-keyed
//! `SceneSnapshotCache`; edit_log falls back to `snapshot_required` above `MAX_FRAME_BYTES`.
//! Non-guarantees: physics state mutation or cold-boot handover fetch.

use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Instant;

use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{sign_frame, sign_sim_state, SigningKey};
use alchemy_protocol::{manifest_key, Message, RenderFrame, SimState};
use anyhow::{Context, Result};
use host_server::{room_aead, room_token};
use room_token::HostPublishSnapshot;
use zenoh::Wait;

use crate::host_loop::{manifest_query_reply_err, read_manifest_query_snapshot, read_publish_gate};
use crate::live_edit;
use crate::presence::lock_or_fatal;
use crate::sim_state;
use crate::snapshot_query;

pub(crate) struct QueryablesConfig {
    pub session: zenoh::Session,
    pub room_id: String,
    pub wire_cap: String,
    pub snapshot_key_expr: String,
    pub sim_state_key_expr: String,
    pub snapshot_cache: Arc<Mutex<RenderFrame>>,
    pub sim_state_cache: Arc<Mutex<Option<SimState>>>,
    pub dual_ast_cache: Arc<Mutex<alchemy_shared_sim::DualAstRuntimeState>>,
    pub publish_snapshot: Arc<RwLock<HostPublishSnapshot>>,
    pub host_signing_key: SigningKey,
    pub room_aead: room_aead::SharedRoomAead,
    pub live_edit: live_edit::SharedLiveEdit,
}

/// Declare and spawn all four late-join / catchup / handover queryables after boot fetch.
pub(crate) fn spawn_all_queryables(cfg: QueryablesConfig) -> Result<()> {
    spawn_snapshot_queryable(
        cfg.session.clone(),
        cfg.snapshot_key_expr,
        cfg.snapshot_cache,
        Arc::clone(&cfg.publish_snapshot),
        cfg.host_signing_key.clone(),
        cfg.room_id.clone(),
        Arc::clone(&cfg.room_aead),
        Arc::clone(&cfg.live_edit),
    )?;
    // S16: incremental EditCommit catchup queryable (`…/edit_log`).
    spawn_edit_log_queryable(
        cfg.session.clone(),
        alchemy_protocol::edit_log_key(&cfg.room_id, &cfg.wire_cap),
        Arc::clone(&cfg.publish_snapshot),
        cfg.room_id.clone(),
        Arc::clone(&cfg.room_aead),
        Arc::clone(&cfg.live_edit),
    )?;
    // #306: cold-join GET on the same …/manifest key (put path stays latest).
    spawn_manifest_queryable(
        cfg.session.clone(),
        manifest_key(&cfg.room_id, &cfg.wire_cap),
        Arc::clone(&cfg.publish_snapshot),
        cfg.room_id.clone(),
        Arc::clone(&cfg.room_aead),
    )?;
    spawn_sim_state_queryable(
        cfg.session,
        cfg.sim_state_key_expr,
        cfg.sim_state_cache,
        cfg.dual_ast_cache,
        cfg.publish_snapshot,
        cfg.host_signing_key,
        cfg.room_id,
        cfg.room_aead,
        cfg.live_edit,
    )?;
    Ok(())
}

fn spawn_manifest_queryable(
    session: zenoh::Session,
    manifest_key_expr: String,
    publish_snapshot: Arc<RwLock<HostPublishSnapshot>>,
    room_id: String,
    room_aead: room_aead::SharedRoomAead,
) -> Result<()> {
    let queryable = session
        .declare_queryable(manifest_key_expr.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_queryable manifest failed: {e}"))?;

    thread::Builder::new()
        .name("zenoh-manifest-q".into())
        .spawn(move || {
            log::info!("queryable ready on {manifest_key_expr}");
            while let Ok(query) = queryable.recv() {
                // x003d / #306: hard-expiry fail-closed includes Manifest GET.
                // Single read so gate + bytes cannot split across hard-expiry.
                let (publish_allowed, bytes) =
                    read_manifest_query_snapshot(&publish_snapshot, Instant::now());
                if let Some(err) = manifest_query_reply_err(publish_allowed, &bytes) {
                    if let Err(reply_err) = query.reply_err(err).wait() {
                        log::warn!("manifest reply_err failed: {reply_err}");
                    }
                    continue;
                }
                let key = manifest_key_expr.clone();
                let env = match room_aead::seal_shared(
                    &room_aead,
                    &room_id,
                    AeadKind::Manifest,
                    &bytes,
                ) {
                    Ok(env) => env,
                    Err(err) => {
                        log::warn!("manifest AEAD seal failed: {err}");
                        if let Err(reply_err) = query.reply_err("manifest AEAD seal failed").wait()
                        {
                            log::warn!("manifest reply_err failed: {reply_err}");
                        }
                        continue;
                    }
                };
                if let Err(err) = query.reply(key, env).wait() {
                    log::warn!("manifest reply failed: {err}");
                }
            }
        })
        .context("spawn manifest queryable thread")?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn spawn_snapshot_queryable(
    session: zenoh::Session,
    snapshot_key_expr: String,
    snapshot: Arc<Mutex<RenderFrame>>,
    publish_snapshot: Arc<RwLock<HostPublishSnapshot>>,
    host_key: SigningKey,
    room_id: String,
    room_aead: room_aead::SharedRoomAead,
    live_edit: live_edit::SharedLiveEdit,
) -> Result<()> {
    let queryable = session
        .declare_queryable(snapshot_key_expr.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_queryable snapshot failed: {e}"))?;

    let scene_snap_cache = snapshot_query::SceneSnapshotCache::new_shared();
    let query_limiter = snapshot_query::SnapshotQueryLimiter::new_shared();

    thread::Builder::new()
        .name("zenoh-snapshot".into())
        .spawn(move || {
            log::info!("queryable ready on {snapshot_key_expr}");
            while let Ok(query) = queryable.recv() {
                // x003d: hard-expiry fail-closed includes snapshot (same as Frame).
                let now = Instant::now();
                let gate = read_publish_gate(&publish_snapshot, now);
                if !gate.publish_allowed {
                    if let Err(err) = query
                        .reply_err("snapshot unavailable (credential hard expiry)")
                        .wait()
                    {
                        log::warn!("snapshot reply_err failed: {err}");
                    }
                    continue;
                }

                let mut frame = lock_or_fatal(&snapshot, "snapshot").clone();
                // Contract: empty = not ready. Do not sign an empty frame as success.
                // Check readiness before consuming the soft token bucket (cold-join retry).
                if frame.upserts.is_empty() {
                    if let Err(err) = query.reply_err("snapshot not ready (no poses yet)").wait() {
                        log::warn!("snapshot reply_err failed: {err}");
                    }
                    continue;
                }

                // P1-1: soft rate limit before any ledger / SceneStore work.
                let session_pub = match query.payload() {
                    Some(payload) if !payload.is_empty() => {
                        if payload.len() > 256 {
                            let _ = query.reply_err("snapshot request too large").wait();
                            continue;
                        }
                        let raw = payload.to_bytes();
                        match room_aead::open_shared(&room_aead, &room_id, AeadKind::Snapshot, &raw)
                        {
                            Ok(plain) => {
                                match snapshot_query::session_pub_from_snapshot_query_plain(
                                    plain.as_ref(),
                                ) {
                                    Ok(pub_bytes) => Some(pub_bytes),
                                    Err(msg) => {
                                        let _ = query.reply_err(msg).wait();
                                        continue;
                                    }
                                }
                            }
                            Err(err) => {
                                log::warn!("snapshot request AEAD open failed: {err}");
                                let _ = query.reply_err("snapshot request AEAD open failed").wait();
                                continue;
                            }
                        }
                    }
                    _ => None,
                };
                let allowed = match query_limiter.lock() {
                    Ok(mut lim) => lim.allow(session_pub.as_ref().map(|p| p.as_slice()), now),
                    Err(_) => {
                        let _ = query.reply_err("snapshot rate limiter poisoned").wait();
                        continue;
                    }
                };
                if !allowed {
                    if let Err(err) = query.reply_err("snapshot rate limited").wait() {
                        log::warn!("snapshot reply_err failed: {err}");
                    }
                    continue;
                }
                // P1-1 / x00b3 + S8 + S12: tip-keyed SceneSnapshot cache; COW rebuild
                // outside `live_edit` (and outside the cache Mutex during proto encode).
                let (scene_rev, scene_snapshot) = match snapshot_query::SceneSnapshotCache::resolve(
                    &scene_snap_cache,
                    &live_edit,
                ) {
                    Ok(v) => v,
                    Err(msg) => {
                        log::warn!("snapshot cache rebuild failed: {msg}");
                        if let Ok(mut lim) = query_limiter.lock() {
                            lim.refund(session_pub.as_ref().map(|p| p.as_slice()), now);
                        }
                        let _ = query.reply_err(msg).wait();
                        continue;
                    }
                };
                frame.scene_rev = scene_rev;
                frame.scene_snapshot = Some(scene_snapshot);
                sign_frame(&host_key, &mut frame);
                let key = snapshot_key_expr.clone();
                let env = match room_aead::seal_shared(
                    &room_aead,
                    &room_id,
                    AeadKind::Snapshot,
                    &frame.encode_to_vec(),
                ) {
                    Ok(env) => env,
                    Err(err) => {
                        log::warn!("snapshot AEAD seal failed: {err}");
                        if let Err(reply_err) = query.reply_err("snapshot AEAD seal failed").wait()
                        {
                            log::warn!("snapshot reply_err failed: {reply_err}");
                        }
                        continue;
                    }
                };
                if let Err(err) = query.reply(key, env).wait() {
                    log::warn!("snapshot reply failed: {err}");
                }
            }
        })
        .context("spawn snapshot thread")?;
    Ok(())
}

/// Incremental `EditCommit` catchup queryable on `…/edit_log` (S16).
///
/// Serves contiguous host-signed commits from [`live_edit::LiveEditLedger`]'s bounded ring buffer,
/// or fails closed with `snapshot_required = true` when the requested `from_scene_rev` is evicted.
#[allow(clippy::too_many_arguments)]
fn spawn_edit_log_queryable(
    session: zenoh::Session,
    edit_log_key_expr: String,
    publish_snapshot: Arc<RwLock<HostPublishSnapshot>>,
    room_id: String,
    room_aead: room_aead::SharedRoomAead,
    live_edit: live_edit::SharedLiveEdit,
) -> Result<()> {
    let queryable = session
        .declare_queryable(edit_log_key_expr.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_queryable edit_log failed: {e}"))?;

    thread::Builder::new()
        .name("zenoh-edit-log".into())
        .spawn(move || {
            log::info!("queryable ready on {edit_log_key_expr}");
            while let Ok(query) = queryable.recv() {
                let gate = read_publish_gate(&publish_snapshot, Instant::now());
                if !gate.publish_allowed {
                    if let Err(err) = query
                        .reply_err("edit_log unavailable (credential hard expiry)")
                        .wait()
                    {
                        log::warn!("edit_log reply_err failed: {err}");
                    }
                    continue;
                }
                let Some(payload) = query.payload() else {
                    let _ = query.reply_err("edit_log request missing payload").wait();
                    continue;
                };
                if payload.len() > 256 {
                    let _ = query.reply_err("edit_log request too large").wait();
                    continue;
                }
                let raw = payload.to_bytes();
                let plain =
                    match room_aead::open_shared(&room_aead, &room_id, AeadKind::EditLog, &raw) {
                        Ok(pt) => pt,
                        Err(err) => {
                            log::warn!("edit_log AEAD open failed: {err}");
                            let _ = query.reply_err("edit_log AEAD open failed").wait();
                            continue;
                        }
                    };
                let req = match alchemy_protocol::EditCatchupRequest::decode(plain.as_ref()) {
                    Ok(r) => r,
                    Err(err) => {
                        log::warn!("edit_log decode failed: {err}");
                        let _ = query.reply_err("edit_log decode failed").wait();
                        continue;
                    }
                };
                let resp = match live_edit.lock() {
                    Ok(led) => led.query_commits_since(req.from_scene_rev),
                    Err(_) => {
                        let _ = query.reply_err("edit_log ledger poisoned").wait();
                        continue;
                    }
                };
                let mut encoded = resp.encode_to_vec();
                if encoded.len() > alchemy_protocol::decode_limits::MAX_FRAME_BYTES {
                    log::warn!(
                        "edit_log response {} B > MAX_FRAME_BYTES; falling back to snapshot_required",
                        encoded.len()
                    );
                    let fallback = alchemy_protocol::EditCatchupResponse {
                        commits: Vec::new(),
                        snapshot_required: true,
                        latest_scene_rev: resp.latest_scene_rev,
                        latest_op_chain_hash: resp.latest_op_chain_hash,
                    };
                    encoded = fallback.encode_to_vec();
                }
                let env = match room_aead::seal_shared(
                    &room_aead,
                    &room_id,
                    AeadKind::EditLog,
                    &encoded,
                ) {
                    Ok(env) => env,
                    Err(err) => {
                        log::warn!("edit_log AEAD seal failed: {err}");
                        let _ = query.reply_err("edit_log AEAD seal failed").wait();
                        continue;
                    }
                };
                if let Err(err) = query.reply(edit_log_key_expr.clone(), env).wait() {
                    log::warn!("edit_log reply failed: {err}");
                }
            }
        })
        .context("spawn edit_log thread")?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn spawn_sim_state_queryable(
    session: zenoh::Session,
    sim_state_key_expr: String,
    sim_state_cache: Arc<Mutex<Option<SimState>>>,
    dual_ast_cache: Arc<Mutex<alchemy_shared_sim::DualAstRuntimeState>>,
    publish_snapshot: Arc<RwLock<HostPublishSnapshot>>,
    host_key: SigningKey,
    room_id: String,
    room_aead: room_aead::SharedRoomAead,
    live_edit: live_edit::SharedLiveEdit,
) -> Result<()> {
    let queryable = session
        .declare_queryable(sim_state_key_expr.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_queryable sim_state failed: {e}"))?;

    thread::Builder::new()
        .name("zenoh-sim-state".into())
        .spawn(move || {
            log::info!("queryable ready on {sim_state_key_expr}");
            while let Ok(query) = queryable.recv() {
                let gate = read_publish_gate(&publish_snapshot, Instant::now());
                if !gate.publish_allowed {
                    if let Err(err) = query
                        .reply_err("sim_state unavailable (credential hard expiry)")
                        .wait()
                    {
                        log::warn!("sim_state reply_err failed: {err}");
                    }
                    continue;
                }
                let state = match lock_or_fatal(&sim_state_cache, "sim_state").clone() {
                    Some(s) if !s.entities.is_empty() => s,
                    _ => {
                        if let Err(err) = query
                            .reply_err("sim_state not ready (no entities yet)")
                            .wait()
                        {
                            log::warn!("sim_state reply_err failed: {err}");
                        }
                        continue;
                    }
                };
                // S24: build and wire-encode the complete PlannedHandoverBundle
                // (SimState + sparse SceneStore + duplicate_origins + Dual-AST runtime state)
                // on demand so the 15Hz physics thread never clones SceneStore.
                let dual_ast_state = lock_or_fatal(&dual_ast_cache, "dual_ast").clone();
                let mut state = if let Ok(led) = live_edit.lock() {
                    sim_state::export_planned_handover_bundle_with_state(
                        state,
                        &led,
                        dual_ast_state,
                    )
                    .into_sim_state_wire()
                } else {
                    state
                };
                sign_sim_state(&host_key, &mut state);
                let key = sim_state_key_expr.clone();
                let env = match room_aead::seal_shared(
                    &room_aead,
                    &room_id,
                    AeadKind::SimState,
                    &state.encode_to_vec(),
                ) {
                    Ok(env) => env,
                    Err(err) => {
                        log::warn!("sim_state AEAD seal failed: {err}");
                        if let Err(reply_err) = query.reply_err("sim_state AEAD seal failed").wait()
                        {
                            log::warn!("sim_state reply_err failed: {reply_err}");
                        }
                        continue;
                    }
                };
                if let Err(err) = query.reply(key, env).wait() {
                    log::warn!("sim_state reply failed: {err}");
                }
            }
        })
        .context("spawn sim_state thread")?;
    Ok(())
}
