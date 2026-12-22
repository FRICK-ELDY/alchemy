//! Alchemy client — boot entry (x0029 Frame TRS + x0026 Manifest seal + x0025 attestation).
//!
//! Guarantees (boot scope):
//! - Zenoh keys from `ROOM_ID` via protocol `*_key` helpers (x0017); `ROOM_ID` validated at boot
//! - Silent / CI: `AUTH_USER` or `ALCHEMY_AUTH_TOKEN` authenticates only (no auto room join);
//!   MainHub then Join a host / Host a room
//! - Boot mesh is empty shell (no Coin / floor draw; x007d). Manifest blake3s → assets GET →
//!   GPU remount after Join/Host (`room` + `SceneGpu::apply_world_mesh_state`; multi-GLB #354)
//! - Surface boot: OpenXR when runtime present, else Desktop; ESC / Menu dash + Exit;
//!   XR boot keeps a Desktop companion; F8 / HMD presence hotswitch (x0053)
//!
//! Per-unit guarantees live in the owning module:
//! - `room` — join / leave / liveliness / token refresh / bus start / mesh remount worker
//! - `bus::{wire, manifest, frame, presence, input, liveliness}` — Zenoh payload gates and threads
//! - `mesh::empty_shell_mesh` — MainHub boot / Leave; `api::assets_fetch` — authenticated GET on remount
//!
//! Non-guarantees: Steal; email verify UI; Quest standalone; WSL HMD;
//! Quest/WebXR hotswitch; Virtual Desktop presence parity; macOS/Linux XR IME

mod api;
mod asset_decode_budget;
mod boot_timing;
mod bus;
mod clipboard;
mod context_radial;
mod dual_editor;
mod friend_refresh;
mod host_supervisor;
mod ime_candidates;
mod inventory;
mod lighting;
mod material;
mod mesh;
mod metrics;
mod nameplate;
mod personal_space;
mod place_read;
mod prefs;
mod render_wgpu;
mod room;
mod scene;
mod spatial_lens;
mod surface;
mod sync;
mod system_ui;
mod tools;
mod turn;
mod virtual_keyboard;
mod voice;
mod world_hit;
mod world_ui;

use alchemy_voice_bus::{friend_cache, peer_presence};

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::sync::{Arc, Mutex};

use alchemy_client_trust::{HostAttestationVerifier, ManifestSealVerifier, WorldJwks};
use alchemy_protocol::{validate_room_id, PROTOCOL_PIN};
use anyhow::{Context, Result};
use api::auth::AuthGate;
use mesh::empty_shell_mesh;
use scene::{SharedState, LOCAL_USER_ROOT_UNSET};

// Room public API for `surface/desktop.rs` (and any future surface).
use room::spawn_token_refresh;
pub use room::{bind_room_after_join, close_zenoh, join_room_with_access, leave_room};

const DEFAULT_ROOM_ID: &str = "local";

#[cfg(feature = "xr-emulator")]
const USAGE: &str = "\
Alchemy client — desktop / XR client.

Usage:
  client [-h|--help] [--xremulator]

Options:
  -h, --help       Print this help and exit (no network, no login)
  --xremulator     OpenXR-free XR emulator + Desktop companion (x0121)

Configuration is via environment variables:
  ROOM_ID                 Room id (default: local)
  AUTH_URL                Auth server base URL
  WORLD_URL               World server base URL
  ASSETS_URL              Assets server base URL
  ZENOH_CONNECT           Zenoh connect endpoint
  AUTH_USER               Silent login username (CI / smoke)
  AUTH_PASSWORD           Silent login password (required with AUTH_USER in release)
  ALCHEMY_AUTH_TOKEN      Bearer access token (skips password login)
  ALCHEMY_FORCE_DESKTOP   If set, force Desktop surface (skip OpenXR)
  ALCHEMY_XR_EMULATOR     If 1, same as --xremulator (CLI is canonical)
  ALCHEMY_XR_EMU_EYE      Emulator eye size WxH (default 960x1080)
  ALCHEMY_XR_EMU_SCRIPT   JSONL input script (fixed dt; x0122)
  ALCHEMY_XR_EMU_CAPTURE_DIR  Directory for capture / F9 stereo PNGs
  RUST_LOG                Log filter (default: info)
";

#[cfg(not(feature = "xr-emulator"))]
const USAGE: &str = "\
Alchemy client — desktop / XR client.

Usage:
  client [-h|--help]

Options:
  -h, --help    Print this help and exit (no network, no login)

Configuration is via environment variables (other CLI flags are not supported):
  ROOM_ID                 Room id (default: local)
  AUTH_URL                Auth server base URL
  WORLD_URL               World server base URL
  ASSETS_URL              Assets server base URL
  ZENOH_CONNECT           Zenoh connect endpoint
  AUTH_USER               Silent login username (CI / smoke)
  AUTH_PASSWORD           Silent login password (required with AUTH_USER in release)
  ALCHEMY_AUTH_TOKEN      Bearer access token (skips password login)
  ALCHEMY_FORCE_DESKTOP   If set, force Desktop surface (skip OpenXR)
  RUST_LOG                Log filter (default: info)
";

fn main() -> Result<()> {
    // Recognize --xremulator so feature-disabled builds can exit with a dedicated message.
    zenoh_connect::early_cli_or_exit_allowing(USAGE, &["--xremulator"]);
    if std::env::args().skip(1).any(|a| a == "--xremulator") {
        #[cfg(not(feature = "xr-emulator"))]
        {
            eprintln!(
                "error: --xremulator requires a build with --features xr-emulator\n\
                 This binary was compiled without the xr-emulator feature."
            );
            std::process::exit(2);
        }
    }

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let boot_timing = Arc::new(boot_timing::BootTiming::start_now());
    let t_prefs_load = std::time::Instant::now();
    let prefs = prefs::operator::load();
    let boot_ep = prefs::operator::boot_endpoints(&prefs);
    boot_timing.add_span_segment(boot_timing::BootSpan::PrefsVault, t_prefs_load);
    let auth_url = boot_ep.auth_url.clone();
    let world_url = boot_ep.world_url.clone();
    let zenoh_connect = boot_ep.zenoh_connect.clone();
    let room_id_raw = std::env::var("ROOM_ID").unwrap_or_else(|_| DEFAULT_ROOM_ID.to_string());
    let room_id = validate_room_id(&room_id_raw)
        .map_err(|e| anyhow::anyhow!("invalid ROOM_ID={room_id_raw:?}: {e}"))?
        .to_string();

    let t_silent = std::time::Instant::now();
    let silent = api::auth::try_silent_session(&auth_url).context("silent auth")?;
    boot_timing.add_span_segment(boot_timing::BootSpan::OperatorRestore, t_silent);
    let auth_mode = if silent.is_some() { "silent" } else { "ui" };
    boot_timing.set_auth_mode(if silent.is_some() {
        boot_timing::BootAuthMode::Silent
    } else {
        boot_timing::BootAuthMode::Ui
    });

    // x00cf: strip legacy plaintext refresh from prefs (migrate into OS vault when possible).
    let mut prefs = prefs;
    let vault = api::refresh_vault::OsRefreshVault;
    let t_vault_mig = std::time::Instant::now();
    if prefs::operator::migrate_legacy_refresh(&mut prefs, &vault) {
        prefs::operator::save(&prefs);
    }
    boot_timing.add_span_segment(boot_timing::BootSpan::PrefsVault, t_vault_mig);

    let mut gate = AuthGate::default();
    let mut boot_pre_connect_notice: Option<(u64, u64, api::operator::PreConnectNotice)> = None;
    let t_restore = std::time::Instant::now();
    if let Some(session) = silent {
        gate.apply_auth_session(session);
        boot_timing.set_restore_kind(boot_timing::BootRestoreKind::Silent);
    } else if prefs.is_auto_resend_blocked_for(&auth_url) {
        log::warn!(
            "onboarding: remember-me auto-restore halted for {auth_url} due to prior operator_id mismatch"
        );
        boot_timing.set_restore_kind(boot_timing::BootRestoreKind::HaltedMismatch);
    } else if prefs.can_auto_restore_for(&auth_url, prefs::operator::now_unix_secs()) {
        // s-966: verify Auth + World `GET /api/v1/operator` before sending saved refresh token.
        match api::operator::gate_boot_auto_restore(
            &mut prefs,
            &auth_url,
            &world_url,
            &vault,
            api::operator::verify_pre_connect,
            api::auth::refresh,
        ) {
            api::operator::BootRestoreOutcome::Restored(session) => {
                log::info!("onboarding: restored session via refresh vault (pre-connect verified)");
                gate.apply_auth_session(session);
                boot_timing.set_restore_kind(boot_timing::BootRestoreKind::Restored);
            }
            api::operator::BootRestoreOutcome::Blocked(notice) => {
                log::info!(
                    "onboarding: pre-connect verification blocked auto-restore ({:?}): {}",
                    notice.category,
                    notice.status_line
                );
                boot_pre_connect_notice = Some((0, 0, notice));
                boot_timing.set_restore_kind(boot_timing::BootRestoreKind::Blocked);
            }
            api::operator::BootRestoreOutcome::VaultEmpty => {
                log::info!("onboarding: remember-me key present but vault empty — scrub");
                boot_timing.set_restore_kind(boot_timing::BootRestoreKind::VaultEmpty);
            }
            api::operator::BootRestoreOutcome::RefreshFailed(err) => {
                log::info!("onboarding: refresh restore failed ({err:#}) — UI login");
                boot_timing.set_restore_kind(boot_timing::BootRestoreKind::Failed);
            }
        }
    } else {
        boot_timing.set_restore_kind(boot_timing::BootRestoreKind::Skipped);
    }
    boot_timing.add_span_segment(boot_timing::BootSpan::OperatorRestore, t_restore);

    let client_metrics = Arc::new(metrics::ClientMetrics::default());
    metrics::maybe_spawn_from_env(Arc::clone(&client_metrics));

    let jwks = Arc::new(WorldJwks::new(&world_url));
    jwks.set_metrics(Arc::clone(&client_metrics) as Arc<dyn alchemy_client_trust::JwksMetrics>);
    // Boot may not have world up yet (silent MainHub or UI onboarding); soft-fail and retry
    // on Join/Host / connection select.
    let t_jwks = std::time::Instant::now();
    if let Err(err) = jwks.refresh() {
        log::warn!("initial world JWKS deferred ({auth_mode}): {err:#}");
        boot_timing.set_jwks_outcome(boot_timing::BootJwksOutcome::Err);
    } else {
        boot_timing.set_jwks_outcome(boot_timing::BootJwksOutcome::Ok);
    }
    boot_timing.record_span(boot_timing::BootSpan::JwksRefresh, t_jwks);
    jwks.spawn_background_refresh();
    let seal = Arc::new(ManifestSealVerifier::new(Arc::clone(&jwks), &room_id));
    let attest = Arc::new(HostAttestationVerifier::new(Arc::clone(&jwks), &room_id));

    let shared = Arc::new(SharedState {
        local_user_root: AtomicU32::new(LOCAL_USER_ROOT_UNSET),
        room_id: Mutex::new(Arc::<str>::from(room_id.clone())),
        wire_cap: Mutex::new(None),
        room_key: Mutex::new(None),
        room_key_epoch: AtomicU64::new(0),
        key_stale: AtomicBool::new(false),
        pending_room_aead: Mutex::new(None),
        bus_generation: AtomicU64::new(0),
        room_key_epoch_probe_at: Mutex::new(None),
        aead_key_refresh_nudge_at: Mutex::new(None),
        room_bus_started: AtomicBool::new(false),
        mtls_reopen_pending: AtomicBool::new(false),
        host_rotation_in_flight: AtomicBool::new(false),
        world_jwks: Arc::clone(&jwks),
        manifest_seal: Arc::clone(&seal),
        host_attest: Arc::clone(&attest),
        auth_url: Mutex::new(auth_url),
        world_url: Mutex::new(world_url),
        assets_url: Mutex::new(boot_ep.assets_url.clone()),
        zenoh_connect: Mutex::new(zenoh_connect),
        auth: Mutex::new(gate),
        intent_session: Mutex::new(None),
        pending_intent_session: Mutex::new(None),
        pending_retry: Mutex::new(None),
        host_pub: Mutex::new(None),
        manifest_gen_rev: Mutex::new(None),
        last_edit_scene_rev: Mutex::new(None),
        last_op_chain_hash: Mutex::new([0u8; 32]),
        last_observed_host_scene_rev: AtomicU64::new(0),
        pending_save_op_id: Mutex::new(None),
        room_save_status: Mutex::new(None),
        inventory_spawn_batch: Mutex::new(scene::InventorySpawnBatch::default()),
        soft_lease_hints: Mutex::new(crate::sync::soft_lease_hint::SoftLeaseHintTable::default()),
        last_world_seal: Mutex::new(None),
        presence_gen_rev: Mutex::new(None),
        pending_presence: Mutex::new(Default::default()),
        liveliness: Mutex::new(None),
        liveliness_prev: Mutex::new(None),
        world: Mutex::new(scene::WorldView::default()),
        last_host_alive_at: Mutex::new(None),
        metrics: Arc::clone(&client_metrics),
        boot_timing: Arc::clone(&boot_timing),
        box_defs: Mutex::new(Arc::new(scene::BoxDefs::default())),
        mesh_entity_id: AtomicU32::new(0),
        scene_meshes: Mutex::new(Vec::new()),
        asset_status: Mutex::new(None),
        pending_world_mesh: Mutex::new(scene::PendingWorldMeshState::empty_shell()),
        pending_mesh_epoch: AtomicU64::new(0),
        remounted_blake3: Mutex::new(std::collections::HashSet::new()),
        mesh_remount_tx: Mutex::new(None),
        remount_enqueued_static_uris: Mutex::new(std::collections::HashSet::new()),
        remount_generation: AtomicU64::new(0),
        auth_work_epoch: AtomicU64::new(0),
        pre_connect_notice: Mutex::new(boot_pre_connect_notice),
        pre_connect_probe_gen: AtomicU64::new(0),
        look: Mutex::new(Default::default()),
        intent: Mutex::new(Default::default()),
        presentation: crate::surface::PresentationGate::default(),
        xr_auth_handoff: Mutex::new(None),
        ime_bridge: crate::surface::ImeBridge::default(),
        dash: Mutex::new(crate::system_ui::SharedDashStore::default()),
        inventory_peer_actions: Mutex::new(Vec::new()),
        grab_release_commits: Mutex::new(Vec::new()),
        last_intent_seq: std::sync::atomic::AtomicU64::new(0),
        last_acked_intent_seq: std::sync::atomic::AtomicU64::new(scene::ACKED_INTENT_SEQ_UNSET),
        inventory_mirror: Mutex::new(crate::system_ui::InventoryMirror::default()),
        worlds_peer_actions: Mutex::new(Vec::new()),
        worlds_mirror: Mutex::new(crate::system_ui::WorldsMirror::default()),
        host_supervisor: Arc::new(crate::host_supervisor::HostSupervisor::default()),
        presence_peer_subs: Mutex::new(Vec::new()),
        presence_peer_sessions: Mutex::new(std::collections::HashMap::new()),
        presence_peer_entities: Mutex::new(std::collections::HashMap::new()),
        voice: crate::voice::control::VoiceRuntime::default(),
        epoch: crate::sync::epoch_view::EpochViewState::new(),
        owned_prediction: Mutex::new(crate::sync::owned_prediction::OwnedPrediction::new()),
        has_held_grab: AtomicBool::new(false),
        scale_mode: AtomicBool::new(false),
        user_scale_uniform: Mutex::new(1.0),
        pending_local: crate::sync::pending_local_ops::PendingLocalGate::new(),
        scene_store: alchemy_shared_sim::SceneStoreSnapshot::default(),
        pending_edits: Mutex::new(
            alchemy_client_core::pending_edits::PendingEditOverlay::default(),
        ),
        undo_stack: Mutex::new(alchemy_client_core::undo_stack::UndoStack::default()),
        undo_status: Mutex::new(None),
        undo_requests: Mutex::new(Vec::new()),
        duplicate_requests: Mutex::new(Vec::new()),
        spatial_lens_commands: Mutex::new(Vec::new()),
        context_radial_commands: Mutex::new(Vec::new()),
        pending_light_attach_ops: Mutex::new(std::collections::HashSet::new()),
        pending_procedural_box_macro_ops: Mutex::new(std::collections::HashMap::new()),
        pending_parent_create_ops: Mutex::new(std::collections::HashMap::new()),
        pending_parent_reparent_ops: Mutex::new(std::collections::HashMap::new()),
        pending_hierarchy_select: Mutex::new(None),
        formula_apply_commits: Mutex::new(Vec::new()),
        volatile_visual_overrides: Mutex::new(Default::default()),
        eye_pose_cache: Mutex::new(None),
    });
    // Sync AUTH/WORLD/ASSETS/ZENOH into process env for supervised host spawn.
    // Same world_url as the JWKS fetch above → apply_endpoints skips a second refresh.
    shared.apply_endpoints(&boot_ep);
    // Silent / remember-me already applied above; push if a supervised host is somehow
    // already Running (normally Idle at boot — no-op). Keeps "access JWT 更新 → AUTH_PUSH".
    let boot_push = shared
        .auth
        .lock()
        .ok()
        .and_then(|g| g.access_token.clone().zip(g.access_expires_in_remaining()));
    if let Some((tok, exp)) = boot_push {
        shared.host_supervisor.push_access_token_retry(&tok, exp);
    }
    log::info!(
        "boot endpoints: auth={} world={} zenoh={}",
        boot_ep.auth_url,
        boot_ep.world_url,
        boot_ep.zenoh_connect
    );

    // Boot never joins a room. Silent / remember-me authenticate only; Worlds Join/Host
    // opens Zenoh and remounts Manifest mesh (x007d).
    log::info!(
        "client x004e starting; protocol_pin={PROTOCOL_PIN} room={room_id} auth_mode={auth_mode} wire_cap=pending"
    );

    spawn_token_refresh(Arc::clone(&shared))?;

    log::info!("zenoh open deferred until Home→Join (operator endpoints may still change)");
    log::info!("room Zenoh bus deferred until Home→Join (x004e); local GUI join starts bus");
    log::info!("boot mesh = empty shell (MainHub; Manifest remount after Join/Host)");

    let mesh = empty_shell_mesh();
    log::info!("mesh ready: empty shell");

    let kind = surface::choose();
    shared.boot_timing.set_surface_kind(match kind {
        surface::SurfaceKind::Desktop => boot_timing::BootSurfaceKind::Desktop,
        surface::SurfaceKind::OpenXr => boot_timing::BootSurfaceKind::OpenXr,
        #[cfg(feature = "xr-emulator")]
        surface::SurfaceKind::XrEmulator => boot_timing::BootSurfaceKind::XrEmulator,
    });
    // Zenoh session is opened later on Worlds Join/Host (None at boot).
    surface::run(kind, mesh, shared, None)?;
    Ok(())
}
