//! Local host-server — x0025 host_pub attestation + x0024 wire-tick + x0023 session.
//!
//! Guarantees:
//! - Internal XPBD tick at 60Hz (x0093); network delta publish at 30Hz
//! - Wire Frame TRS sampled from Epoch Curr (Rapier removed; no kinematic mirror)
//! - Input: Ed25519 session bind (Token on bind only) + `is_finite` (x0023 / x0021)
//! - SceneManifest from world DemoScene + attestation + seal; Frames / Presence signed (x0027)
//! - x003d: credential / ManifestSeal HTTP on a background worker; physics evaluates
//!   hard expiry each tick. Transient refresh failure keeps last good creds; hard expiry
//!   stops Manifest/Presence/Frame/**snapshot+manifest queryables** without exiting the process.
//!   Resume synthesizes wire `removes` + full upserts from the last `last_sent` view
//! - x0042: Zenoh Frame/Manifest/Presence `put().wait()` on `zenoh-publish`; physics
//!   submits wire-agnostic pose samples / jobs (encode+sign stay in the worker)
//! - `…/snapshot` queryable for late join (refused while gated); pose cache = full `last_sent`
//!   roster (#359), not dirty-only Frame samples; pure pose deltas on `…/frame`.
//!   P1-1: tip-keyed `SceneSnapshot` proto cache rebuilt from COW outside `live_edit`;
//!   per-`session_pub` / anonymous soft token buckets before ledger work
//! - `…/manifest` queryable for cold join host_pub (#306; same AEAD as put; refused while gated / empty)
//! - `…/sim_state` queryable for planned handover (x00b0; Room AEAD + host sig; refused while gated)
//! - `ALCHEMY_HOST_BOOT_MODE=cold|planned_handover|crash_promote` (default cold)
//! - P1-4: `ALCHEMY_EXPECTED_OP_CHAIN_HASH` (64 hex) from world/supervisor for Planned /
//!   CrashPromote SceneStore quarantine; CrashPromote uses `select_best_crash_scene_candidate`;
//!   Planned fails closed when wire `SimState` lacks `scene_snapshot`
//! - Empty deltas: **no publish and no `net_tick` advance**; snapshot tick = last published (x0024)
//! - Per-`sub` Intent/Grab → Manifest user_root slots (≤ `USER_ROOT_SLOTS_MAX` DoS; x004d / x009b);
//!   Presence Leave / liveliness jti grace (x0022)
//! - x0040 / x0077 / x009c: Intent rate after Ed25519 (steady: after seq eval, before
//!   `last_seq` commit, Leave-exempt; bind: soft-global 20/10s + per-`session_pub` 5/2s
//!   before JWT, Leave **not** exempt; successful JWT **refunds** global; key is
//!   Ed25519 `session_pub` not ZenohId; `by_session_pub` ≤ `MAX_BIND_PUBS` with idle GC
//!   on last **successful** consume; failed JWT drops per-pub **only if unbound**;
//!   rebind GC skips the new pub). JWKS hard stale on Room Token verify
//! - Zenoh keys from `ROOM_ID` via protocol `*_key` helpers (x0017)
//! - Slice E / x001e: Zenoh `host_control` off by default; `ALCHEMY_HOST_CONTROL=1` to enable
//! - x0032 / x009f / s-1224: supervised pipe IPC (or standalone localhost TCP) shutdown + AUTH_PUSH
//!
//! Non-guarantees:
//! - Steal / rotation follow / Dual-AST Kernel / polished Walk / verifier
//! - Rapier bit-exact parity; capsule Walk extrude; production default `mvcc_xpbd`
//! - Authenticated remote (WAN) host shutdown
//! - Full UGC scene editor (x006d only appends one mesh entry via world HTTP)
//! - rkyv / bytemuck wire (encode is protobuf inside network worker today)
//! - Intent temporary ban / Zenoh peer ACL
//! - Unlimited Ed25519 cost on unbound steady floods (no sub bucket until bind)
//! - Join denial while soft-global is drained by failed-JWT flood; new-pub join while
//!   bind-pub map is full and every row stays hot within `BIND_PUB_IDLE`
//! - App→host last-good IPC; automatic prev `host_pub` discovery; `drot` restore; `…/edit`
//! - P1-4: world HTTP persistence of `op_chain_hash`; HostSupervisor auto-inject of
//!   `ALCHEMY_EXPECTED_OP_CHAIN_HASH`; multi-peer crash scene candidate collection
//!   (host receives env + selects among candidates already provided)

#![forbid(unsafe_code)]

mod boot_resume;
mod boot_session;
mod control_rate;
mod edit;
mod finite;
mod host_control;
mod host_ipc;
mod host_loop;
mod input_gate;
mod inventory_despawn;
mod inventory_spawn;
mod kick_evict;
mod live_edit;
mod network_worker;
mod pose_delta;
mod presence;
mod queryables;
mod scrub;
mod sim;
mod sim_backend;
mod sim_state;
mod snapshot_query;
mod wire_tick;

use host_server::{intent_rate, metrics, room_aead, room_token, session};

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes};
use alchemy_protocol::{
    frame_key, host_control_key, input_key, liveliness_wildcard, manifest_key, presence_key,
    scrub_key, sim_state_key, snapshot_key, user_root_slots_from_entries, validate_room_id,
    RenderFrame, PROTOCOL_PIN, USER_ROOT_SLOTS_MAX,
};
use anyhow::{Context, Result};
use host_loop::{read_publish_gate, HostLoop, HostLoopParts, NET_HZ, PHYSICS_HZ};
use intent_rate::IntentRateLimiter;
use network_worker::{spawn_network_worker, NetworkWorkerConfig};
use presence::{lock_or_fatal, PresenceIntents, PRESENCE_SLOT_TTL};
use room_token::{
    default_auth_url, fetch_room_scene, is_tos_reconsent_error, AuthBrokerInbox,
    HostCredentialChain, RoomTokenVerifier, SharedHostHttpAuth,
};
use session::SessionTable;
use sim::USER_ROOT_ENTITY_FIRST;
use sim_state::HostBootMode;
use zenoh::Wait;

const DEFAULT_ZENOH_CONNECT: &str = "tcp/127.0.0.1:7447";
const DEFAULT_WORLD_URL: &str = "http://127.0.0.1:4003";
const DEFAULT_ROOM_ID: &str = "local";

fn zenoh_connect_endpoint() -> String {
    std::env::var("ZENOH_CONNECT").unwrap_or_else(|_| DEFAULT_ZENOH_CONNECT.to_string())
}

fn open_zenoh() -> Result<zenoh::Session> {
    zenoh_connect::open_client(&zenoh_connect_endpoint())
}

fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let supervised = if host_ipc::pipe_mode_enabled() {
        Some(host_ipc::read_supervised_bootstrap().context("supervised pipe bootstrap")?)
    } else {
        None
    };

    let world_url = std::env::var("WORLD_URL").unwrap_or_else(|_| DEFAULT_WORLD_URL.to_string());
    let room_id_raw = std::env::var("ROOM_ID").unwrap_or_else(|_| DEFAULT_ROOM_ID.to_string());
    let room_id = validate_room_id(&room_id_raw)
        .map_err(|e| anyhow::anyhow!("invalid ROOM_ID={room_id_raw:?}: {e}"))?
        .to_string();
    let auth_url = default_auth_url();
    let host_control_mode = if host_control::zenoh_control_enabled() {
        "zenoh-opt-in"
    } else {
        "disabled"
    };

    let host_signing_key = generate_signing_key();
    let host_pub = public_key_bytes(&host_signing_key);

    let host_metrics = Arc::new(metrics::HostMetrics::default());
    // Before `spawn_input_gate`: sets `duration_logger_active` so zenoh-input does not
    // also emit 5s `input gate:` while TimingLog's `input_timing` owns that aggregate.
    metrics::maybe_spawn_from_env(Arc::clone(&host_metrics));
    let verifier = Arc::new(RoomTokenVerifier::new(&world_url, &room_id));
    verifier.set_metrics(Arc::clone(&host_metrics));
    verifier.refresh_jwks().context("initial JWKS fetch")?;
    verifier.spawn_background_refresh();
    let creds = HostCredentialChain::bootstrap_with_pipe_broker(
        &auth_url,
        &world_url,
        &room_id,
        &host_pub,
        verifier.as_ref(),
        supervised.as_ref().and_then(|s| s.broker.as_ref()),
    )
    .map_err(|e| {
        let e = e.context("bootstrap auth → host Room Token → HostAttestation");
        if is_tos_reconsent_error(&e) {
            // x014a: no Terms consent → no host. Exit with a dedicated code so the parent can
            // open its re-consent prompt (stderr is not captured by the supervisor).
            log::error!("{e:#}");
            std::process::exit(alchemy_protocol::host_ipc::EXIT_TOS_RECONSENT_REQUIRED);
        }
        e
    })?;
    log::info!(
        "auth JWT + host Room Token (role=host) + HostAttestation acquired; credential worker refresh enabled (fail-closed on hard expiry)"
    );

    let wire_cap = creds.wire_cap.clone();
    let room_aead = room_aead::shared_room_aead(creds.room_key, creds.room_key_epoch);
    if let Some((prev_key, prev_epoch)) = creds.room_key_prev {
        let grace = creds
            .host_hard_expire_at
            .checked_duration_since(Instant::now())
            .unwrap_or(room_aead::DEFAULT_PREV_GRACE);
        if let Ok(mut keys) = room_aead.write() {
            let _ = keys.apply_token_key(
                creds.room_key,
                creds.room_key_epoch,
                grace,
                Some((prev_key, prev_epoch)),
            );
        }
    }
    let manifest_key_expr = manifest_key(&room_id, &wire_cap);
    let frame_key_expr = frame_key(&room_id, &wire_cap);
    // x00c0: `…/frame/cell/{cx}_{cy}_{cz}` publishers are declared on demand per dirty CellId.
    let frame_cell_interest = format!("{frame_key_expr}/cell/*");
    let input_key_expr = input_key(&room_id, &wire_cap);
    let scrub_key_expr = scrub_key(&room_id, &wire_cap);
    let presence_key_expr = presence_key(&room_id, &wire_cap);
    let snapshot_key_expr = snapshot_key(&room_id, &wire_cap);
    let sim_state_key_expr = sim_state_key(&room_id, &wire_cap);
    let host_control_key_expr = host_control_key(&room_id, &wire_cap);
    let liveliness_key_expr = liveliness_wildcard(&room_id, &wire_cap);
    let boot_mode = HostBootMode::from_env().map_err(anyhow::Error::msg)?;

    log::info!(
        "host-server x004e starting; protocol_pin={PROTOCOL_PIN} physics_hz={PHYSICS_HZ} net_hz={NET_HZ} boot_mode={boot_mode:?} manifest={manifest_key_expr} frame={frame_key_expr} frame_cell={frame_cell_interest} snapshot={snapshot_key_expr} sim_state={sim_state_key_expr} input={input_key_expr} scrub={scrub_key_expr} presence={presence_key_expr} liveliness={liveliness_key_expr} host_control={host_control_key_expr}({host_control_mode}) world={world_url} auth={auth_url} room={room_id} wire_cap_len={} user_root_band={USER_ROOT_ENTITY_FIRST}..{} presence_ttl_secs={}",
        wire_cap.len(),
        USER_ROOT_ENTITY_FIRST + USER_ROOT_SLOTS_MAX as u32 - 1,
        PRESENCE_SLOT_TTL.as_secs()
    );

    // Scene is fetched at boot; x006d take-out may append mesh entries via world HTTP.
    let room_scene = fetch_room_scene(&world_url, &room_id, &creds.host_token, &creds.pop_key)
        .context("fetch world DemoScene (GET …/scene)")?;
    // x0039: scene body is sealed against world DB — local blake3 override cannot get a seal.
    if let Ok(override_blake3) = std::env::var("ALCHEMY_BLOB_BLAKE3") {
        if !override_blake3.is_empty() {
            anyhow::bail!(
                "ALCHEMY_BLOB_BLAKE3 is incompatible with canonical ManifestSeal (x0039); unset it or change the world DemoScene"
            );
        }
    }
    let user_root_slots = user_root_slots_from_entries(&room_scene.entries)
        .context("invalid user_root entries in world scene (x004d)")?;
    log::info!(
        "world scene loaded revision={} entries={} user_root_slots={user_root_slots} (band max={USER_ROOT_SLOTS_MAX})",
        room_scene.revision,
        room_scene.entries.len()
    );
    let shared_scene = Arc::new(RwLock::new(room_scene.clone()));
    let force_reseal = Arc::new(AtomicBool::new(false));

    let presence = Arc::new(Mutex::new(PresenceIntents::with_slots(user_root_slots)));
    let sessions = Arc::new(Mutex::new(SessionTable::default()));
    let intent_rates = Arc::new(Mutex::new(IntentRateLimiter::new()));
    let kick_handles = kick_evict::KickEvictHandles {
        presence: Arc::clone(&presence),
        sessions: Arc::clone(&sessions),
        rates: Arc::clone(&intent_rates),
        denied: kick_evict::shared_denied_subs(),
        force_key_sync: Arc::new(AtomicBool::new(false)),
    };
    let snapshot_cache = Arc::new(Mutex::new(RenderFrame {
        tick: 0,
        host_time_ms: 0,
        upserts: vec![],
        removes: vec![],
        host_sig: vec![],
        ..Default::default()
    }));

    // Bootstrap already applied world mtls or allocate into env when configured (x0066/x004e).
    // Re-run allocate only if env still empty and allocation_token is present
    // (`allocate_if_configured` sets ZENOH_TLS_CONNECT_* itself).
    if !creds.allocation_token.is_empty() && !zenoh_connect::mtls_env_ready() {
        if let Some(id) = zenoh_connect::allocate_if_configured(&creds.allocation_token)
            .context("relay allocate (host)")?
        {
            log::info!("relay allocate ok cn={} role={}", id.cn, id.role);
        }
    }
    let session = open_zenoh().context("open zenoh session")?;
    input_gate::spawn_input_gate(
        session.clone(),
        input_key_expr,
        room_id.clone(),
        Arc::clone(&room_aead),
        Arc::clone(&verifier),
        Arc::clone(&presence),
        Arc::clone(&sessions),
        Arc::clone(&intent_rates),
        Arc::clone(&kick_handles.denied),
        Arc::clone(&host_metrics),
    )?;
    let scrub_overlays = scrub::ScrubOverlayTable::shared();
    scrub::spawn_scrub_gate(
        session.clone(),
        scrub_key_expr,
        room_id.clone(),
        Arc::clone(&room_aead),
        Arc::clone(&sessions),
        Arc::clone(&scrub_overlays),
    )?;
    input_gate::spawn_liveliness_watcher(
        session.clone(),
        &room_id,
        &wire_cap,
        Arc::clone(&presence),
    )?;
    host_control::spawn_listener(session.clone(), &room_id, &wire_cap)?;
    let auth_broker = AuthBrokerInbox::new();
    host_ipc::spawn_listener(
        auth_broker.clone(),
        kick_handles.clone(),
        supervised.as_ref().map(|s| s.ipc_token.clone()),
    )
    .context("host IPC listener")?;
    let http_auth: SharedHostHttpAuth = creds.http_auth.clone();
    let (spawn_tx, spawn_inbox) = inventory_spawn::SpawnInbox::pair();
    let (despawn_tx, despawn_inbox) = inventory_despawn::DespawnInbox::pair();
    let despawn_resync_tx = despawn_tx.clone();
    let (live_tx, live_inbox) = live_edit::LiveEditInbox::pair();
    let live_edit = live_edit::new_shared_live_edit();
    boot_session::seed_live_edit_ledger(
        &live_edit,
        &shared_scene,
        creds.host_generation,
        &host_signing_key,
    )?;
    boot_session::spawn_scene_edit_listeners(
        &session,
        &room_id,
        &wire_cap,
        &room_aead,
        &world_url,
        &sessions,
        &presence,
        &http_auth,
        &shared_scene,
        &live_edit,
        spawn_tx,
        despawn_tx,
        live_tx,
        &host_signing_key,
        &force_reseal,
        &snapshot_cache,
    )?;

    let manifest_pub = session
        .declare_publisher(manifest_key_expr)
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_publisher manifest failed: {e}"))?;
    let presence_pub = session
        .declare_publisher(presence_key_expr)
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_publisher presence failed: {e}"))?;
    let frame_pub = session
        .declare_publisher(frame_key_expr)
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_publisher frame failed: {e}"))?;

    // Snapshot / Manifest / sim_state queryables are declared AFTER boot fetch (below) so
    // planned/crash get cannot race our own not-ready replies against the old host.
    let sim_state_cache = Arc::new(Mutex::new(None));
    let dual_ast_cache = Arc::new(Mutex::new(
        alchemy_shared_sim::DualAstRuntimeState::default(),
    ));
    let init_pub = boot_session::publish_initial_state_and_spawn_creds(
        &manifest_pub,
        &presence_pub,
        &room_id,
        &auth_url,
        &world_url,
        &host_pub,
        &host_signing_key,
        &room_scene,
        Arc::clone(&shared_scene),
        Arc::clone(&force_reseal),
        Arc::clone(&room_aead),
        creds,
        verifier,
        auth_broker,
        kick_handles,
    )?;
    let last_publish_denied_log = Instant::now() - Duration::from_secs(60);

    // x0042: move publishers to network worker (boot puts above stay on main).
    let net = spawn_network_worker(NetworkWorkerConfig {
        manifest_pub,
        presence_pub,
        frame_pub,
        session: session.clone(),
        wire_cap: wire_cap.clone(),
        snapshot_cache: Arc::clone(&snapshot_cache),
        host_key: host_signing_key.clone(),
        room_id: room_id.clone(),
        room_aead: Arc::clone(&room_aead),
    })?;
    let outbound = net.hub;
    let publish_stats = net.stats;

    let (physics, resume_sim_tick, initial_dual_ast_state) = boot_resume::boot_physics_world(
        boot_mode,
        &session,
        &room_id,
        &wire_cap,
        &room_aead,
        &room_scene,
        init_pub.loco_mode,
        init_pub.move_speed,
        &live_edit,
    )?;
    debug_assert_eq!(physics.user_root_slot_count(), user_root_slots);
    let grabbable_n = physics.boxes.grabbable.iter().filter(|&&g| g).count();
    let last_root = USER_ROOT_ENTITY_FIRST + physics.user_root_slot_count() as u32 - 1;
    log::info!(
        "XPBD world ready (backend={} resume_sim_tick={resume_sim_tick} mesh={:?} + user_roots {USER_ROOT_ENTITY_FIRST}..{last_root} + boxes={} grabbable={grabbable_n} mode={:?}); rows={}",
        physics.backend().as_str(),
        physics.mesh_entity_id(),
        physics.boxes.len(),
        physics.loco_mode(),
        physics.entity_count()
    );

    // Seed cache + declare queryables only after boot fetch completed (x00b0 review).
    {
        let host_generation =
            read_publish_gate(&init_pub.publish_snapshot, Instant::now()).host_generation;
        let seeded = physics.export_sim_state(
            &room_id,
            host_generation,
            init_pub.manifest_revision,
            resume_sim_tick,
            resume_sim_tick / (PHYSICS_HZ / NET_HZ),
        );
        *lock_or_fatal(&sim_state_cache, "sim_state") = Some(seeded);
        if let Some(ref st) = initial_dual_ast_state {
            *lock_or_fatal(&dual_ast_cache, "dual_ast") = st.clone();
        }
    }
    queryables::spawn_all_queryables(queryables::QueryablesConfig {
        session: session.clone(),
        room_id: room_id.clone(),
        wire_cap: wire_cap.clone(),
        snapshot_key_expr,
        sim_state_key_expr,
        snapshot_cache,
        sim_state_cache: Arc::clone(&sim_state_cache),
        dual_ast_cache: Arc::clone(&dual_ast_cache),
        publish_snapshot: Arc::clone(&init_pub.publish_snapshot),
        host_signing_key: host_signing_key.clone(),
        room_aead: Arc::clone(&room_aead),
        live_edit: Arc::clone(&live_edit),
    })?;

    let physics_period = Duration::from_nanos(1_000_000_000 / PHYSICS_HZ);
    let dt = 1.0 / PHYSICS_HZ as f32;
    let mut next_physics = Instant::now();
    let live_commit = Some(live_edit::LiveCommitPublisher::new(
        session,
        alchemy_protocol::edit_key(&room_id, &wire_cap),
        room_id.clone(),
        room_aead,
        host_signing_key,
    ));
    let mut host = HostLoop::new(HostLoopParts {
        physics,
        outbound: Arc::clone(&outbound),
        publish_stats,
        presence,
        sessions,
        intent_rates,
        publish_snapshot: init_pub.publish_snapshot,
        spawn_inbox,
        despawn_inbox,
        despawn_resync_tx,
        overlay_resync: Some(host_metrics.overlay_resync()),
        live_inbox,
        live_edit,
        live_commit,
        shared_scene,
        force_reseal,
        world_url,
        http_auth,
        dt,
        manifest_bytes: init_pub.manifest_bytes,
        manifest_revision: init_pub.manifest_revision,
        manifest_epoch: init_pub.manifest_epoch,
        last_manifest: init_pub.last_manifest,
        last_presence: init_pub.last_presence,
        last_presence_rev: init_pub.last_presence_rev,
        last_publish_denied_log,
        resume_sim_tick,
        room_id,
        sim_state_cache,
        dual_ast_cache,
        initial_dual_ast_state,
        scrub_overlays,
    });

    loop {
        if host_ipc::shutdown_requested() {
            log::info!("launcher IPC shutdown requested — leaving main loop (exit 0)");
            break;
        }
        let scheduled = next_physics;
        // Gate clock = pre-sleep `now` (pre-x0099 contract; see HostLoop::tick).
        let now = Instant::now();
        if now < scheduled {
            std::thread::sleep(scheduled - now);
        }
        let started = Instant::now();
        let late_ms = started.saturating_duration_since(scheduled).as_millis() as u64;
        host_metrics.set_tick_lateness_ms(late_ms);
        next_physics = scheduled + physics_period;
        host.tick(now);
        // #321: wall time of one physics tick (excludes schedule sleep).
        // Histogram is lock-free; window/log live off this thread (see metrics).
        let tick_us = started.elapsed().as_micros() as u64;
        host_metrics.observe_tick_duration_us(tick_us);
    }
    outbound.stop();
    Ok(())
}
