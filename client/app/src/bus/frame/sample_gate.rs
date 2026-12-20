//! Frame sample AEAD/decode/apply gate, NeedResync cooldown, and aggregated gate logging.

use std::collections::HashSet;
use std::time::Instant;

use alchemy_protocol::decode_limits::{check_frame, check_payload_bytes, WireClass};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::{Message, RenderFrame};
use zenoh::bytes::ZBytes;

use super::apply::{apply_frame, ApplyFrameOutcome};
use super::snapshot::{fetch_snapshot_interest, SNAPSHOT_GAP_RESYNC_COOLDOWN};
use crate::bus::wire::open_zenoh_payload;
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

/// Handle one sealed frame sample (AEAD / decode / apply / optional Room gap→snapshot).
pub(super) fn handle_frame_sample(
    shared: &SharedState,
    session: &zenoh::Session,
    bytes: &ZBytes,
    opts: FrameSampleOpts<'_>,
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
    let payload = match open_zenoh_payload(shared, AeadKind::Frame, bytes) {
        Ok((pt, _)) => pt,
        Err(err) => {
            gates.dropped_aead += 1;
            log::warn!("drop RenderFrame: AEAD: {err}");
            return;
        }
    };
    if let Err(err) = check_payload_bytes(WireClass::Frame, payload.len()) {
        gates.dropped_limits += 1;
        log::warn!("drop RenderFrame: {err}");
        return;
    }
    match RenderFrame::decode(payload.as_ref()) {
        Ok(frame) => {
            if let Err(err) = check_frame(&frame) {
                gates.dropped_limits += 1;
                log::warn!("drop RenderFrame: {err}");
                return;
            }
            match apply_frame(
                shared, frame, /* replace */ false, from_room, /* interest_near */ None,
                /* interest_lod */ None,
            ) {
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
                        log::warn!(
                            "frame NeedResync (tick gap) with gap_resync=false; skip snapshot get"
                        );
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
                        clear_enter_pending_after_interest_snapshot(
                            applied,
                            enter_snapshot_pending,
                        );
                    }
                }
            }
        }
        Err(err) => log::warn!("RenderFrame decode failed: {err}"),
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
