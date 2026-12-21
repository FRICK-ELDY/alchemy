//! Frame sample AEAD/decode/apply gate, NeedResync cooldown, and aggregated gate logging.

use std::collections::HashSet;
use std::time::Instant;

use alchemy_protocol::frame_delta::{
    parse_host_pub, verify_and_decode_frame_delta_with_key, FrameDeltaError,
};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{VerifyingKey, PUBLIC_KEY_LENGTH};
use zenoh::bytes::ZBytes;

use super::apply::{apply_frame_delta, ApplyFrameOutcome};
use super::snapshot::{fetch_snapshot_interest, SNAPSHOT_GAP_RESYNC_COOLDOWN};
use crate::bus::wire::open_zenoh_payload_into;
use crate::bus::GATE_LOG_INTERVAL;
use crate::scene::SharedState;

pub(super) struct FrameGateCounters {
    pub(super) dropped_limits: u64,
    pub(super) dropped_aead: u64,
    pub(super) applied: u64,
    pub(super) dropped_tick: u64,
    pub(super) need_resync: u64,
    pub(super) dropped_backpressure: u64,
    pub(super) dropped_lod_backpressure: u64,
}

/// Options for [`handle_frame_sample`] gap→snapshot / Interest prune (keeps arity low).
pub(super) struct FrameSampleOpts<'a> {
    pub(super) from_room: bool,
    pub(super) gap_resync: bool,
    /// When `Some` and gap→snapshot fires, prune Moore-exterior under the same lock.
    pub(super) interest_near: Option<&'a HashSet<[i32; 3]>>,
    /// x00c7c: mid-band keep set paired with `interest_near` on snapshot prune.
    pub(super) interest_lod: Option<&'a HashSet<[i32; 3]>>,
    /// Cleared when an interest-scoped Room snapshot applies (enter need already satisfied).
    pub(super) enter_snapshot_pending: Option<&'a mut bool>,
}

/// Per-subscriber-thread cache of the parsed Ed25519 verifying key to avoid
/// per-frame `Vec<u8>` cloning and curve decompression on the 60 Hz hot path.
pub(super) type HostKeyCache = Option<([u8; PUBLIC_KEY_LENGTH], VerifyingKey)>;

fn resolve_host_verifying_key(
    shared: &SharedState,
    cache: &mut HostKeyCache,
) -> Option<VerifyingKey> {
    let guard = shared.host_pub.lock().ok()?;
    let raw = guard.as_deref()?;
    let raw_arr: [u8; PUBLIC_KEY_LENGTH] = raw.try_into().ok()?;
    if let Some((cached_raw, cached_vk)) = *cache {
        if cached_raw == raw_arr {
            return Some(cached_vk);
        }
    }
    let vk = match parse_host_pub(&raw_arr) {
        Ok(vk) => vk,
        Err(err) => {
            log::warn!("drop FrameDelta: invalid host_pub: {err}");
            *cache = None;
            return None;
        }
    };
    *cache = Some((raw_arr, vk));
    Some(vk)
}

/// Handle one sealed frame sample (AEAD / decode / apply / optional Room gap→snapshot).
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_frame_sample(
    shared: &SharedState,
    session: &zenoh::Session,
    bytes: &ZBytes,
    opts: FrameSampleOpts<'_>,
    plaintext_buf: &mut Vec<u8>,
    host_key_cache: &mut HostKeyCache,
    resync_cooldown_until: &mut Instant,
    gates: &mut FrameGateCounters,
) {
    let FrameSampleOpts {
        from_room,
        gap_resync,
        interest_near,
        interest_lod,
        enter_snapshot_pending,
    } = opts;
    if let Err(err) = open_zenoh_payload_into(shared, AeadKind::Frame, bytes, plaintext_buf) {
        gates.dropped_aead += 1;
        log::warn!("drop FrameDelta: AEAD: {err}");
        return;
    }
    let Some(host_vk) = resolve_host_verifying_key(shared, host_key_cache) else {
        log::warn!("drop FrameDelta: host_pub not yet known from Manifest");
        return;
    };
    let delta = match verify_and_decode_frame_delta_with_key(&host_vk, plaintext_buf.as_slice()) {
        Ok(delta) => delta,
        Err(err) => {
            if matches!(
                err,
                FrameDeltaError::PayloadTooLarge { .. } | FrameDeltaError::Limit(_)
            ) {
                gates.dropped_limits += 1;
            }
            log::warn!("drop FrameDelta: {err}");
            return;
        }
    };
    match apply_frame_delta(shared, &delta, from_room) {
        ApplyFrameOutcome::Applied => {
            gates.applied += 1;
        }
        ApplyFrameOutcome::Dropped => {
            gates.dropped_tick += 1;
        }
        ApplyFrameOutcome::NeedResync => {
            gates.need_resync += 1;
            // x0024 / x00c4: active frame path (Room XOR cell) may fetch Room `…/snapshot`.
            // Cooldown sheds bursty NeedResync (gap storms / snapshot get storms).
            // x00c6c: this path must not pause Intent publish or owned prediction —
            // those live on other threads / input surfaces; we only refresh wire.
            let now = Instant::now();
            if now < *resync_cooldown_until {
                return;
            }
            *resync_cooldown_until = now + SNAPSHOT_GAP_RESYNC_COOLDOWN;
            // Production callers always pass `gap_resync=true` (Room default + cell
            // mainline). `false` is kept as an apply-only API for tests / future paths.
            if !gap_resync {
                log::warn!("frame NeedResync (tick gap) with gap_resync=false; skip snapshot get");
                return;
            }
            if let Some(cap) = shared.wire_cap() {
                let applied = fetch_snapshot_interest(
                    session,
                    shared.get_room_id().as_ref(),
                    &cap,
                    shared,
                    interest_near,
                    interest_lod,
                );
                // Gap snapshot with Interest prune already converges enter need.
                clear_enter_pending_after_interest_snapshot(applied, enter_snapshot_pending);
            }
        }
    }
}

/// Clear Interest-enter pending after a successful interest-scoped Room snapshot (gap or enter).
pub(super) fn clear_enter_pending_after_interest_snapshot(
    applied: bool,
    enter_snapshot_pending: Option<&mut bool>,
) {
    if applied {
        if let Some(pending) = enter_snapshot_pending {
            *pending = false;
        }
    }
}

pub(super) fn maybe_log_frame_gate(
    thread_name: &str,
    last_gate_log: &mut Instant,
    gates: &mut FrameGateCounters,
) {
    if last_gate_log.elapsed() < GATE_LOG_INTERVAL {
        return;
    }
    let noisy = gates.dropped_limits > 0
        || gates.dropped_aead > 0
        || gates.need_resync > 0
        || gates.dropped_backpressure > 0
        || gates.dropped_lod_backpressure > 0;
    if noisy {
        log::info!(
            "frame gate ({thread_name}): applied={} dropped_tick={} need_resync={} dropped_limits={} dropped_aead={} dropped_backpressure={} dropped_lod_backpressure={} (last ~5s)",
            gates.applied,
            gates.dropped_tick,
            gates.need_resync,
            gates.dropped_limits,
            gates.dropped_aead,
            gates.dropped_backpressure,
            gates.dropped_lod_backpressure
        );
    } else if gates.applied > 0 || gates.dropped_tick > 0 {
        log::debug!(
            "frame gate ({thread_name}): applied={} dropped_tick={} (last ~5s)",
            gates.applied,
            gates.dropped_tick
        );
    }
    gates.dropped_limits = 0;
    gates.dropped_aead = 0;
    gates.applied = 0;
    gates.dropped_tick = 0;
    gates.need_resync = 0;
    gates.dropped_backpressure = 0;
    gates.dropped_lod_backpressure = 0;
    *last_gate_log = Instant::now();
}
