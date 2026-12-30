//! Cell-mainline dedicated keys: `…/visual_overrides` and `…/grab_correct/{slot}` (s-1205).
//!
//! Guarantees: AEAD kind match, decode limits, host_sig verify, then apply. Visual overrides
//! are a full replace. Grab correction uses one message's tick / ack / pose / holder.
//! Cell `FrameDelta` apply does not drive these tables.
//!
//! Non-guarantees: Room opt-out (`ALCHEMY_ROOM_FRAME=1`) still uses Room frames; lod.

use std::sync::Arc;
use std::thread;

use alchemy_protocol::decode_limits::{
    decode_grab_correct_checked, decode_visual_overrides_checked,
};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::{verify_grab_correct, verify_visual_overrides};
use alchemy_protocol::{
    entity_holder_slot, grab_correct_key, visual_overrides_key, GrabCorrect, VisualOverridesState,
    USER_ROOT_ENTITY_FIRST,
};
use anyhow::{Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::subscription::CELL_INTEREST_POLL;
use crate::bus::wire::open_zenoh_payload_into;
use crate::scene::{SharedState, VisualOverrideEntry, LOCAL_USER_ROOT_UNSET};

/// Apply a verified Room visual-override table (full replace) and room-wide acks.
pub(crate) fn apply_visual_overrides_state(shared: &SharedState, state: &VisualOverridesState) {
    let _ = shared.volatile_visual_overrides.apply_wire_at_tick(
        state.tick,
        state.visual_overrides.iter().map(VisualOverrideEntry::from),
        || shared.note_room_acked_intent_seq(state.acked_intent_seq.iter().copied()),
    );
}

/// Apply one verified grab-correction sample for the local slot.
pub(crate) fn apply_grab_correct(shared: &SharedState, sample: &GrabCorrect) {
    let Some(local_slot) = shared.local_entity_holder().and_then(entity_holder_slot) else {
        return;
    };
    if sample.slot != u32::from(local_slot) {
        return;
    }
    if sample.exists && !grab_pose_finite(sample) {
        log::warn!(
            "drop grab_correct: non-finite pose entity={}",
            sample.entity_id
        );
        return;
    }
    shared.apply_local_grab_correct(sample);
}

fn grab_pose_finite(sample: &GrabCorrect) -> bool {
    let finite = [
        sample.x, sample.y, sample.z, sample.qx, sample.qy, sample.qz, sample.qw, sample.sx,
        sample.sy, sample.sz,
    ]
    .iter()
    .all(|v| v.is_finite());
    let n2 = sample.qx * sample.qx
        + sample.qy * sample.qy
        + sample.qz * sample.qz
        + sample.qw * sample.qw;
    finite && n2.is_finite() && n2 > 1e-24
}

fn host_pub_bytes(shared: &SharedState) -> Option<Vec<u8>> {
    shared.host_pub.lock().ok().and_then(|g| g.clone())
}

/// Subscribe to Room `…/visual_overrides` (cell mainline).
pub(crate) fn spawn_visual_overrides_subscriber(
    session: zenoh::Session,
    room_id: String,
    wire_cap: String,
    shared: Arc<SharedState>,
) -> Result<()> {
    let key = visual_overrides_key(&room_id, &wire_cap);
    let subscriber = session
        .declare_subscriber(key.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_subscriber visual_overrides failed: {e}"))?;
    thread::Builder::new()
        .name("zenoh-overrides".into())
        .spawn(move || {
            log::info!("subscribed to {key} (s-1205 visual overrides + acks)");
            let mut plaintext = Vec::new();
            while let Ok(sample) = subscriber.recv() {
                let bytes: ZBytes = sample.payload().clone();
                if let Err(err) = open_zenoh_payload_into(
                    &shared,
                    AeadKind::VisualOverrides,
                    &bytes,
                    &mut plaintext,
                ) {
                    log::warn!("drop visual_overrides: AEAD: {err}");
                    continue;
                }
                let state = match decode_visual_overrides_checked(&plaintext) {
                    Ok(s) => s,
                    Err(err) => {
                        log::warn!("drop visual_overrides: {err}");
                        continue;
                    }
                };
                let Some(host_pub) = host_pub_bytes(&shared) else {
                    log::warn!("drop visual_overrides: host_pub not yet known");
                    continue;
                };
                if let Err(err) = verify_visual_overrides(&host_pub, &state) {
                    log::warn!("drop visual_overrides: bad host_sig: {err}");
                    continue;
                }
                apply_visual_overrides_state(&shared, &state);
            }
        })
        .context("spawn visual_overrides subscriber")?;
    Ok(())
}

/// Subscribe to local `…/grab_correct/{slot}` once Presence assigns `local_user_root`.
pub(crate) fn spawn_grab_correct_subscriber(
    session: zenoh::Session,
    room_id: String,
    wire_cap: String,
    shared: Arc<SharedState>,
) -> Result<()> {
    thread::Builder::new()
        .name("zenoh-grab-correct".into())
        .spawn(move || {
            let mut plaintext = Vec::new();
            let mut current_slot: Option<u8> = None;
            let mut subscriber = None;
            loop {
                if session.is_closed() {
                    break;
                }
                let slot = local_slot(&shared);
                // Retry declare when the previous attempt failed (subscriber stays None).
                if slot != current_slot || (slot.is_some() && subscriber.is_none()) {
                    subscriber = None;
                    current_slot = slot;
                    if let Some(slot) = slot {
                        let key = grab_correct_key(&room_id, &wire_cap, slot);
                        match session.declare_subscriber(key.clone()).wait() {
                            Ok(sub) => {
                                log::info!("subscribed to {key} (s-1205 grab correction)");
                                subscriber = Some(sub);
                            }
                            Err(e) => {
                                log::warn!("declare_subscriber {key} failed: {e}");
                            }
                        }
                    }
                }
                let Some(sub) = subscriber.as_ref() else {
                    thread::sleep(CELL_INTEREST_POLL);
                    continue;
                };
                match sub.recv_timeout(CELL_INTEREST_POLL) {
                    Ok(Some(sample)) => {
                        let bytes: ZBytes = sample.payload().clone();
                        if let Err(err) = open_zenoh_payload_into(
                            &shared,
                            AeadKind::GrabCorrect,
                            &bytes,
                            &mut plaintext,
                        ) {
                            log::warn!("drop grab_correct: AEAD: {err}");
                            continue;
                        }
                        let msg = match decode_grab_correct_checked(&plaintext) {
                            Ok(m) => m,
                            Err(err) => {
                                log::warn!("drop grab_correct: {err}");
                                continue;
                            }
                        };
                        let Some(host_pub) = host_pub_bytes(&shared) else {
                            log::warn!("drop grab_correct: host_pub not yet known");
                            continue;
                        };
                        if let Err(err) = verify_grab_correct(&host_pub, &msg) {
                            log::warn!("drop grab_correct: bad host_sig: {err}");
                            continue;
                        }
                        apply_grab_correct(&shared, &msg);
                    }
                    Ok(None) => {}
                    Err(_) => {
                        // Timeout or closed; re-check slot / session.
                    }
                }
            }
        })
        .context("spawn grab_correct subscriber")?;
    Ok(())
}

fn local_slot(shared: &SharedState) -> Option<u8> {
    let id = shared.local_user_root();
    if id == LOCAL_USER_ROOT_UNSET || id < USER_ROOT_ENTITY_FIRST {
        return None;
    }
    let slot = id - USER_ROOT_ENTITY_FIRST;
    u8::try_from(slot).ok()
}
