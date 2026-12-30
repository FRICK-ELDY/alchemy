//! Zenoh session open/close, idempotent room bus startup, exclusive frame subscribe mode, and post-join bind.

use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::thread;

#[allow(deprecated)]
use alchemy_protocol::CELL_FRAME_SUB_ENV;
use alchemy_protocol::{
    edit_key, frame_key, input_key, manifest_key, presence_key, room_frame_sub_enabled,
    ROOM_FRAME_SUB_ENV,
};
use anyhow::{Context, Result};
use zenoh::Wait;

use crate::bus::audio::spawn_audio_bus;
use crate::bus::edit::spawn_edit_commit_subscriber;
use crate::bus::frame::{
    spawn_cell_interest_subscriber, spawn_frame_subscriber, spawn_grab_correct_subscriber,
    spawn_visual_overrides_subscriber,
};
use crate::bus::input::spawn_input_publisher;
use crate::bus::liveliness::declare_room_alive;
use crate::bus::manifest::spawn_manifest_subscriber;
use crate::bus::presence::spawn_presence_subscriber;
use crate::scene::{MeshRemountJob, SharedState};

use super::remount::start_room_bus_with_remount;

/// Keep process env in sync for zenoh-connect helpers that still read `ZENOH_CONNECT`.
fn sync_zenoh_connect_env(endpoint: &str) {
    std::env::set_var("ZENOH_CONNECT", endpoint);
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
                spawn_visual_overrides_subscriber(
                    session.clone(),
                    room_id.as_ref().to_owned(),
                    wire_cap.to_string(),
                    Arc::clone(shared),
                )?;
                spawn_grab_correct_subscriber(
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
