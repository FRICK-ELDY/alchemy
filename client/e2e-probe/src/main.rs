//! x001f / x0023 / x0038 / x003a / x0046 / x0069 / x0108 hermetic E2E probe — no GUI.
//!
//! Guarantees: against a running auth/world/assets/zenohd (+ host-server), asserts
//! login → Room Token → signed InputEvent put → RenderFrame with upserts + user_root;
//! **x0108**: Moore `…/frame/cell/{cx}_{cy}_{cz}` (origin ≤27) delivers a sealed Frame
//! (default client mainline; Room `…/frame` kept for compatibility asserts);
//! adversarial suite does not stop host Frame publish (x0038 / x003a / x0046 / x0069).
//!
//! Manifest dual-wall (x0069): probe **subscribes** `…/manifest` as a verifying guest and
//! asserts both gates — **Case A** AEAD discard (plaintext / wrong-room key / oversize
//! envelope) and **Case B** post-AEAD discard (correct `room_key`+AAD wrapping corrupt
//! protobuf or pin/empty-`world_seal` Manifest). Cryptographically valid old-seal JWT
//! replay / GUI leave remain unit-tested in alchemy-protocol / client.
//! Non-guarantees: Token refresh, WAN, R2, GUI leave path, Frame signature check.

mod adversarial;
mod auth_http;
mod wire;

use std::env;
use std::thread;
use std::time::{Duration, Instant};

use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes};
use alchemy_protocol::{
    frame_cell_key, frame_key, input_key, moore_neighborhood_cells, snapshot_key,
    user_root_entity_last, validate_room_id, Message, RenderFrame, PROTOCOL_PIN,
    USER_ROOT_ENTITY_FIRST,
};
use anyhow::{anyhow, bail, Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use adversarial::run_adversarial_suite;
use auth_http::{fetch_room_token, health_get, login, open_zenoh};
use wire::{
    decode_frame_delta_envelope, frame_delta_has_user_root, move_input, open_zenoh_sample,
    put_input,
};

/// Defaults match `docker-compose.e2e.yml` host ports (offset from day-to-day :4002 stack).
const DEFAULT_AUTH_URL: &str = "http://127.0.0.1:4102";
const DEFAULT_WORLD_URL: &str = "http://127.0.0.1:4103";
const DEFAULT_ASSETS_URL: &str = "http://127.0.0.1:4104";
const DEFAULT_ZENOH_CONNECT: &str = "tcp/127.0.0.1:7547";
const DEFAULT_ROOM_ID: &str = "local";
const DEFAULT_AUTH_USER: &str = "alice";
const DEFAULT_AUTH_PASSWORD: &str = "Password1";
const DEFAULT_TIMEOUT_SECS: u64 = 45;

/// Defaults in this text must match `DEFAULT_*` above (`concat!` cannot use const items).
/// Drift is caught by `usage_defaults_match_consts` below.
const USAGE: &str = "\
Alchemy e2e-probe — hermetic E2E probe (no GUI).

Usage:
  e2e-probe [-h|--help]

Options:
  -h, --help    Print this help and exit (no network, no login)

Requires a running auth/world/assets/zenoh stack (e.g. docker-compose.e2e.yml).
Configuration is via environment variables (other CLI flags are not supported):
  AUTH_URL            Auth base URL (default: http://127.0.0.1:4102)
  WORLD_URL           World base URL (default: http://127.0.0.1:4103)
  ASSETS_URL          Assets base URL (default: http://127.0.0.1:4104)
  ZENOH_CONNECT       Zenoh connect endpoint (default: tcp/127.0.0.1:7547)
  ROOM_ID             Room id (default: local)
  AUTH_USER           Login username (default: alice)
  AUTH_PASSWORD       Login password (default: set; see source)
  E2E_TIMEOUT_SECS    Overall timeout seconds (default: 45)
  RUST_LOG            Log filter (default: info)
";

fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

fn main() -> Result<()> {
    zenoh_connect::early_cli_or_exit(USAGE);

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let auth_url = env_or("AUTH_URL", DEFAULT_AUTH_URL);
    let world_url = env_or("WORLD_URL", DEFAULT_WORLD_URL);
    let assets_url = env_or("ASSETS_URL", DEFAULT_ASSETS_URL);
    let zenoh_connect = env_or("ZENOH_CONNECT", DEFAULT_ZENOH_CONNECT);
    let room_id_raw = env_or("ROOM_ID", DEFAULT_ROOM_ID);
    let room_id = validate_room_id(&room_id_raw)
        .map_err(|e| anyhow!("invalid ROOM_ID={room_id_raw:?}: {e}"))?
        .to_string();
    let user = env_or("AUTH_USER", DEFAULT_AUTH_USER);
    let password = env_or("AUTH_PASSWORD", DEFAULT_AUTH_PASSWORD);
    let timeout_secs: u64 = env_or("E2E_TIMEOUT_SECS", &DEFAULT_TIMEOUT_SECS.to_string())
        .parse()
        .context("E2E_TIMEOUT_SECS")?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);

    log::info!(
        "e2e-probe start; protocol_pin={PROTOCOL_PIN} auth={auth_url} world={world_url} assets={assets_url} zenoh={zenoh_connect} room={room_id} timeout_secs={timeout_secs}"
    );

    health_get(&auth_url).context("auth health (is compose up?)")?;
    health_get(&world_url).context("world health")?;
    health_get(&assets_url).context("assets health")?;
    log::info!("health ok (auth/world/assets)");

    let access = login(&auth_url, &user, &password)?;
    log::info!("login ok");

    // x003e: mint session key before Token so cnf.spk matches bind Intent.
    let session_key = generate_signing_key();
    let room = fetch_room_token(
        &world_url,
        &room_id,
        &access,
        "guest",
        &public_key_bytes(&session_key),
    )?;
    let room_token = room.token;
    let wire_cap = room.wire_cap;
    let room_key = room.room_key;
    log::info!(
        "Room Token ok (role=guest, len={}, wire_cap_len={})",
        room_token.len(),
        wire_cap.len()
    );

    let session = open_zenoh(&zenoh_connect).context("open zenoh (is zenohd up?)")?;
    let frame_k = frame_key(&room_id, &wire_cap);
    let input_k = input_key(&room_id, &wire_cap);

    let subscriber = session
        .declare_subscriber(frame_k.clone())
        .wait()
        .map_err(|e| anyhow!("declare_subscriber frame: {e}"))?;
    log::info!("subscribed {frame_k}");

    // x0108: default client mainline is Moore cell keys — assert sealed Frame on cell path.
    let moore = moore_neighborhood_cells(0, 0, 0);
    let mut cell_subs = Vec::with_capacity(moore.len());
    for [cx, cy, cz] in moore {
        let cell_k = frame_cell_key(&room_id, &wire_cap, cx, cy, cz);
        let sub = session
            .declare_subscriber(cell_k.clone())
            .wait()
            .map_err(|e| anyhow!("declare_subscriber cell {cell_k}: {e}"))?;
        cell_subs.push((cell_k, sub));
    }
    log::info!(
        "subscribed Moore cell keys around 0_0_0 (n={}; x0108)",
        cell_subs.len()
    );

    thread::sleep(Duration::from_millis(200));

    let mut intent_seq = 1u64;
    put_input(
        &session,
        &input_k,
        &room_id,
        &room_key,
        &move_input(&session_key, Some(&room_token), intent_seq),
    )?;
    log::info!("put valid signed InputEvent (bind) on {input_k}");

    let mut saw_upserts = false;
    let mut saw_user_root = false;
    let mut saw_host_sig = false;
    let mut saw_cell_frame = false;
    let mut frames = 0u32;
    let mut cell_frames = 0u32;

    while Instant::now() < deadline {
        if let Ok(Some(sample)) = subscriber.try_recv() {
            let bytes: ZBytes = sample.payload().clone();
            match open_zenoh_sample(&room_id, &room_key, AeadKind::Frame, &bytes) {
                Ok(payload) => match decode_frame_delta_envelope(payload.as_ref()) {
                    Ok(delta) => {
                        frames += 1;
                        if payload[..64].iter().any(|&b| b != 0) {
                            saw_host_sig = true;
                        }
                        if delta.upserts().is_some_and(|u| !u.is_empty()) {
                            saw_upserts = true;
                        }
                        if frame_delta_has_user_root(&delta) {
                            saw_user_root = true;
                        }
                    }
                    Err(err) => log::warn!("FrameDelta decode failed: {err}"),
                },
                Err(err) => log::warn!("FrameDelta AEAD open failed: {err}"),
            }
        }

        for (_cell_k, cell_sub) in &cell_subs {
            if let Ok(Some(sample)) = cell_sub.try_recv() {
                let bytes: ZBytes = sample.payload().clone();
                match open_zenoh_sample(&room_id, &room_key, AeadKind::Frame, &bytes) {
                    Ok(payload) => match decode_frame_delta_envelope(payload.as_ref()) {
                        Ok(delta) => {
                            cell_frames += 1;
                            // Require a non-empty cell payload: host dirty/keyframe
                            // cell frames always carry upserts and/or removes. Empty
                            // sig-only samples are not treated as mainline delivery.
                            let has_upserts = delta.upserts().is_some_and(|u| !u.is_empty());
                            let has_removes = delta.removes().is_some_and(|r| !r.is_empty());
                            if payload[..64].iter().any(|&b| b != 0) && (has_upserts || has_removes)
                            {
                                saw_cell_frame = true;
                            }
                        }
                        Err(err) => log::warn!("cell FrameDelta decode failed: {err}"),
                    },
                    Err(err) => log::warn!("cell FrameDelta AEAD open failed: {err}"),
                }
            }
        }

        if saw_upserts && saw_user_root && saw_host_sig && saw_cell_frame {
            break;
        }

        // Re-put while waiting so a missed first input still assigns presence.
        if !saw_user_root {
            intent_seq += 1;
            // Keep Token on retries until presence assigns (bind may have been missed).
            let _ = put_input(
                &session,
                &input_k,
                &room_id,
                &room_key,
                &move_input(&session_key, Some(&room_token), intent_seq),
            );
        }
        thread::sleep(Duration::from_millis(50));
    }

    if !saw_upserts {
        bail!(
            "timeout waiting for FrameDelta with upserts (frames_seen={frames}; is host-server publishing?)"
        );
    }
    log::info!("FrameDelta with upserts ok (frames_seen={frames})");

    if !saw_host_sig {
        bail!("timeout waiting for FrameDelta host_sig (64 bytes; s-899)");
    }
    log::info!("FrameDelta host_sig present ok");

    if !saw_user_root {
        bail!(
            "timeout waiting for user_root entity ({}..{}) after valid input (frames_seen={frames})",
            USER_ROOT_ENTITY_FIRST,
            user_root_entity_last()
        );
    }
    log::info!("user_root upsert after valid input ok");

    if !saw_cell_frame {
        bail!(
            "timeout waiting for sealed Moore cell Frame (cell_frames={cell_frames}; \
             ACL/host dual-publish cell path broken? x0108)"
        );
    }
    log::info!("Moore cell sealed Frame ok (cell_frames={cell_frames}; x0108)");

    // Snapshot queryable should return a signed full pose set (x0023).
    let snap_k = snapshot_key(&room_id, &wire_cap);
    let mut saw_snapshot = false;
    match session.get(&snap_k).wait() {
        Ok(receiver) => {
            while let Ok(reply) = receiver.recv() {
                if let Ok(sample) = reply.result() {
                    let bytes: ZBytes = sample.payload().clone();
                    if let Ok(payload) =
                        open_zenoh_sample(&room_id, &room_key, AeadKind::Snapshot, &bytes)
                    {
                        if let Ok(frame) = RenderFrame::decode(payload.as_ref()) {
                            if frame.host_sig.len() == 64 && !frame.upserts.is_empty() {
                                saw_snapshot = true;
                                break;
                            }
                        }
                    }
                }
            }
        }
        Err(err) => log::warn!("snapshot get failed: {err}"),
    }
    if !saw_snapshot {
        bail!("snapshot queryable on {snap_k} did not return signed upserts");
    }
    log::info!("snapshot queryable ok ({snap_k})");

    run_adversarial_suite(
        &session,
        &subscriber,
        &room_id,
        &wire_cap,
        &room_key,
        &input_k,
    )?;

    println!(
        "e2e-probe: ok (login→token→input→frame+user_root+moore-cell; adversarial: Manifest Case A/B + oversize; x0108)"
    );
    Ok(())
}

#[cfg(test)]
mod usage_sync_tests {
    use super::*;

    #[test]
    fn usage_defaults_match_consts() {
        assert!(
            USAGE.contains(DEFAULT_AUTH_URL),
            "USAGE AUTH_URL default drifted from DEFAULT_AUTH_URL"
        );
        assert!(
            USAGE.contains(DEFAULT_WORLD_URL),
            "USAGE WORLD_URL default drifted from DEFAULT_WORLD_URL"
        );
        assert!(
            USAGE.contains(DEFAULT_ASSETS_URL),
            "USAGE ASSETS_URL default drifted from DEFAULT_ASSETS_URL"
        );
        assert!(
            USAGE.contains(DEFAULT_ZENOH_CONNECT),
            "USAGE ZENOH_CONNECT default drifted from DEFAULT_ZENOH_CONNECT"
        );
        assert!(
            USAGE.contains(DEFAULT_ROOM_ID),
            "USAGE ROOM_ID default drifted from DEFAULT_ROOM_ID"
        );
        assert!(
            USAGE.contains(DEFAULT_AUTH_USER),
            "USAGE AUTH_USER default drifted from DEFAULT_AUTH_USER"
        );
        let timeout = DEFAULT_TIMEOUT_SECS.to_string();
        assert!(
            USAGE.contains(&timeout),
            "USAGE E2E_TIMEOUT_SECS default drifted from DEFAULT_TIMEOUT_SECS"
        );
    }
}
