//! PresenceState subscriber (x0026 `host_sig`, x003a gen/rev gate).
//!
//! Guarantees:
//! - PROTOCOL_PIN, `host_sig` (against Manifest-attested `host_pub`), and `(host_generation,
//!   revision)` monotonic gate checked before apply; regression → discard (x003a)
//! - Verify failure → discard (keep joined); leave only on explicit Leave (x0038)
//! - Class-specific decode byte/count limits and AEAD failure → drop (x003b)
//! - Presence arriving before Manifest attests `host_pub` is stashed (latest 1 sample, tagged
//!   with `room_epoch`) and drained through the exact same `host_sig` + gen/rev gate once
//!   Manifest sets `host_pub` (s-828)
//! - Camera follows Presence-assigned local `user_root`; lost assignment while joined requests
//!   Intent rebind
//! - Subscriber holds `WeakSession` only (session clone dropped) so `close()` ends `recv`
//!
//! Non-guarantees: establishing `host_pub` (see `bus::manifest`), Virtual Desktop presence parity,
//! reliable delivery of Presence puts.

use std::sync::Arc;
use std::thread;
use std::time::Instant;

use alchemy_client_trust::gate_presence_pin;
use alchemy_protocol::decode_limits::{check_payload_bytes, check_presence, WireClass};
use alchemy_protocol::generation_gate::{decide_presence_gen_rev, GenRev, GenRevDecision};
use alchemy_protocol::wire_aead::AeadKind;
use alchemy_protocol::wire_crypto::verify_presence;
use alchemy_protocol::{Message, PresenceState, PROTOCOL_PIN};
use anyhow::{Context, Result};
use zenoh::bytes::ZBytes;
use zenoh::Wait;

use super::wire::open_zenoh_payload;
use super::GATE_LOG_INTERVAL;
use crate::peer_presence::{build_peer_entities, build_peer_sessions};
use crate::scene::{SharedState, LOCAL_USER_ROOT_UNSET};

/// Latest decoded `PresenceState` received before Manifest attested `host_pub` (s-828).
pub(crate) struct PendingPresence {
    pub(crate) room_epoch: u64,
    pub(crate) state: PresenceState,
}

/// Bounded 1-slot buffer for a `PresenceState` awaiting Manifest `host_pub` attestation.
#[derive(Default)]
pub(crate) struct PendingPresenceSlot {
    entry: Option<PendingPresence>,
}

impl PendingPresenceSlot {
    pub(crate) fn stash(&mut self, room_epoch: u64, state: PresenceState) {
        self.entry = Some(PendingPresence { room_epoch, state });
    }

    pub(crate) fn take_for_epoch(&mut self, current_room_epoch: u64) -> Option<PendingPresence> {
        let pending = self.entry.take()?;
        (pending.room_epoch == current_room_epoch).then_some(pending)
    }

    pub(crate) fn clear(&mut self) {
        self.entry = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PresenceApplyOutcome {
    Applied,
    DeferredNoHost,
    DroppedSig,
    DroppedGenRev,
    DroppedStaleRoom,
}

/// Apply a decoded, pin-checked `PresenceState` using an already-attested `host_pub`.
fn apply_presence_with_host_pub(
    shared: &SharedState,
    host_pub: &[u8],
    state: PresenceState,
    report_epoch: u64,
) -> PresenceApplyOutcome {
    if let Err(err) = verify_presence(host_pub, &state) {
        log::warn!("drop PresenceState: bad host_sig: {err}");
        return PresenceApplyOutcome::DroppedSig;
    }
    // The watermark lock is held from the decision to the commit, and the Manifest
    // generation is read under it: a Presence that passed the gate for an old
    // generation cannot commit after a newer Manifest already moved on (x0151).
    // Lock order here: presence_gen_rev → manifest_gen_rev (never the reverse).
    let Ok(mut rev_slot) = shared.presence_gen_rev.lock() else {
        return PresenceApplyOutcome::DroppedGenRev;
    };
    let mut report_subs: Option<Vec<String>> = None;
    let manifest_gen = shared
        .manifest_gen_rev
        .lock()
        .ok()
        .and_then(|g| g.map(|gr| gr.host_generation));
    let known_presence = *rev_slot;
    let incoming = GenRev {
        host_generation: state.host_generation,
        revision: state.revision,
    };
    let local_sub = shared
        .auth
        .lock()
        .ok()
        .and_then(|g| g.local_sub.clone())
        .unwrap_or_default();
    match decide_presence_gen_rev(manifest_gen, known_presence, incoming) {
        GenRevDecision::AcceptFirst | GenRevDecision::AcceptSameOrForward => {
            // The peer table moves **before** the generation watermark: voice
            // (x0151) arms on the watermark, so it must never see the new
            // generation next to the previous generation's peer keys.
            // Without a local sub nothing can be told apart from "us": no peers.
            let known: &[_] = if local_sub.is_empty() {
                &[]
            } else {
                &state.assignments
            };
            if let Ok(mut slot) = shared.presence_peer_subs.lock() {
                slot.clear();
                for a in known {
                    if a.sub != local_sub && !a.sub.is_empty() {
                        slot.push(a.sub.clone());
                    }
                }
            }
            if let Ok(mut slot) = shared.presence_peer_sessions.lock() {
                *slot = build_peer_sessions(known, &local_sub);
            }
            if let Ok(mut slot) = shared.presence_peer_entities.lock() {
                *slot = build_peer_entities(known, &local_sub);
                // x0154: copy the sub list (Presence rate, not audio rate) and
                // hand it to the report flow **after** the Presence locks are
                // released: the audio threads take `ring` → `presence_gen_rev`
                // and the UI takes `ReportFlow` → `ring`, so calling into the
                // flow while holding `presence_gen_rev` would close a cycle.
                report_subs = Some(slot.keys().cloned().collect());
            }
            *rev_slot = Some(incoming);
            // Keepalive even when Frame net_tick is idle (empty deltas · x0024).
            shared.note_host_alive();
        }
        other => {
            log::warn!(
                "drop PresenceState: gen/rev gate {:?} (incoming gen={} rev={} manifest_gen={:?} known={:?})",
                other,
                incoming.host_generation,
                incoming.revision,
                manifest_gen,
                known_presence
            );
            return PresenceApplyOutcome::DroppedGenRev;
        }
    }
    drop(rev_slot);
    if let Some(subs) = report_subs {
        // Remember who was here (metadata only) so a report stays possible
        // after they or we leave. `report_epoch` predates the receive: a
        // Leave since then bumped it, and the flow drops this peer list
        // instead of marking the old room's peers present again.
        shared.voice.reports.note_presence_at(
            report_epoch,
            &shared.get_room_id(),
            subs.iter().map(String::as_str),
            std::time::Instant::now(),
        );
    }
    if local_sub.is_empty() {
        if shared.local_user_root() != LOCAL_USER_ROOT_UNSET {
            shared.set_local_user_root(LOCAL_USER_ROOT_UNSET);
        }
        return PresenceApplyOutcome::Applied;
    }
    let mine = resolve_local_user_root(&state, &local_sub);
    match mine {
        Some(entity_id) => {
            let prev = shared.local_user_root();
            if prev != entity_id {
                shared.set_local_user_root(entity_id);
                log::info!(
                    "Presence: local sub={local_sub} → user_root entity {entity_id} (revision={})",
                    state.revision
                );
            }
        }
        None => {
            // Rebind only when we *lost* a prior assignment (not first-join wait).
            let had_slot = shared.local_user_root() != LOCAL_USER_ROOT_UNSET;
            if had_slot {
                shared.set_local_user_root(LOCAL_USER_ROOT_UNSET);
                log::warn!(
                    "Presence: local sub={local_sub} left assignments (revision={})",
                    state.revision
                );
                let joined = shared
                    .auth
                    .lock()
                    .ok()
                    .map(|g| g.is_joined())
                    .unwrap_or(false);
                if joined {
                    shared.request_intent_rebind("Presence missing while steady");
                }
            }
        }
    }
    PresenceApplyOutcome::Applied
}

fn resolve_local_user_root(state: &PresenceState, local_sub: &str) -> Option<u32> {
    if local_sub.is_empty() {
        return None;
    }
    state
        .assignments
        .iter()
        .find(|a| a.sub == local_sub)
        .map(|a| a.entity_id)
}

/// Apply a decoded `PresenceState`, or stash it if Manifest has not attested `host_pub` yet (s-828).
fn apply_or_stash_presence(
    shared: &SharedState,
    state: PresenceState,
    room_epoch: u64,
) -> PresenceApplyOutcome {
    if room_epoch != shared.voice.reports.room_epoch() {
        return PresenceApplyOutcome::DroppedStaleRoom;
    }
    if let Some(host_pub) = shared.host_pub.lock().ok().and_then(|g| g.clone()) {
        return apply_presence_with_host_pub(shared, &host_pub, state, room_epoch);
    }
    // Manifest has not attested `host_pub` yet (common on Start session / cold join).
    // Stash the latest decoded sample so `bus::manifest` drains it immediately on accept.
    shared.stash_pending_presence(room_epoch, state);
    // Double-check against a concurrent Manifest accept that ran between the `host_pub` read
    // and `stash_pending_presence` (TOCTOU race guard).
    if shared.host_pub.lock().ok().is_some_and(|g| g.is_some()) {
        if let Some(outcome) = drain_pending_presence(shared) {
            return outcome;
        }
    }
    PresenceApplyOutcome::DeferredNoHost
}

/// Drain any `PresenceState` stashed before Manifest attested `host_pub` (s-828).
///
/// Called by `bus::manifest` right after `host_pub` and `manifest_gen_rev` are committed.
/// Runs the exact same `verify_presence` + `(host_generation, revision)` gate as live samples.
pub(crate) fn drain_pending_presence(shared: &SharedState) -> Option<PresenceApplyOutcome> {
    let current_room_epoch = shared.voice.reports.room_epoch();
    let pending = shared.take_pending_presence(current_room_epoch)?;
    let host_pub = shared.host_pub.lock().ok().and_then(|g| g.clone())?;
    let outcome =
        apply_presence_with_host_pub(shared, &host_pub, pending.state, pending.room_epoch);
    if outcome == PresenceApplyOutcome::Applied {
        log::info!(
            "Presence: applied stashed PresenceState right after Manifest attested host_pub"
        );
    }
    Some(outcome)
}

pub(crate) fn spawn_presence_subscriber(
    session: zenoh::Session,
    key: String,
    shared: Arc<SharedState>,
) -> Result<()> {
    let subscriber = session
        .declare_subscriber(key.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_subscriber presence failed: {e}"))?;

    // Drop owned clone here — Subscriber holds WeakSession; Leave uses close() to end recv.
    // Do not move `Session` into the thread (strong retain blocks Drop-auto-close).
    drop(session);

    thread::Builder::new()
        .name("zenoh-presence".into())
        .spawn(move || {
            log::info!("subscribed to {key} (Presence; local_sub from AuthGate)");
            let mut dropped_pin: u64 = 0;
            let mut deferred_no_host: u64 = 0;
            let mut dropped_sig: u64 = 0;
            let mut dropped_gen_rev: u64 = 0;
            let mut dropped_decode: u64 = 0;
            let mut dropped_limits: u64 = 0;
            let mut dropped_aead: u64 = 0;
            let mut last_gate_log = Instant::now();
            loop {
                // x0154: the stay-in-room counter is read **before** blocking for the next
                // sample, so a Leave that happens anywhere between receiving, decrypting and
                // handing over the peer list makes the flow drop that list. No Presence lock is
                // held here (the flow lock is never taken while holding one).
                let report_epoch = shared.voice.reports.room_epoch();
                let Ok(sample) = subscriber.recv() else {
                    break;
                };
                'sample: {
                    let bytes: ZBytes = sample.payload().clone();
                    let payload = match open_zenoh_payload(&shared, AeadKind::Presence, &bytes) {
                        Ok((pt, _)) => pt,
                        Err(err) => {
                            dropped_aead += 1;
                            log::warn!("drop PresenceState: AEAD: {err}");
                            break 'sample;
                        }
                    };
                    if let Err(err) = check_payload_bytes(WireClass::Presence, payload.len()) {
                        dropped_limits += 1;
                        log::warn!("drop PresenceState: {err}");
                        break 'sample;
                    }
                    match PresenceState::decode(payload.as_ref()) {
                        Ok(state) => {
                            if let Err(err) = check_presence(&state) {
                                dropped_limits += 1;
                                log::warn!("drop PresenceState: {err}");
                                break 'sample;
                            }
                            if let Err(reason) = gate_presence_pin(&state.protocol_pin) {
                                dropped_pin += 1;
                                log::warn!(
                                    "drop PresenceState: {reason} (pin={:?} want={PROTOCOL_PIN})",
                                    state.protocol_pin
                                );
                                break 'sample;
                            }
                            match apply_or_stash_presence(&shared, state, report_epoch) {
                                PresenceApplyOutcome::Applied
                                | PresenceApplyOutcome::DroppedStaleRoom => {}
                                PresenceApplyOutcome::DeferredNoHost => {
                                    deferred_no_host += 1;
                                    log::info!(
                                        "stash PresenceState: host_pub not yet attested (will drain on Manifest)"
                                    );
                                }
                                PresenceApplyOutcome::DroppedSig => {
                                    dropped_sig += 1;
                                }
                                PresenceApplyOutcome::DroppedGenRev => {
                                    dropped_gen_rev += 1;
                                }
                            }
                        }
                        Err(err) => {
                            dropped_decode += 1;
                            log::warn!("drop PresenceState: decode failed: {err}");
                        }
                    }
                } // 'sample
                if last_gate_log.elapsed() >= GATE_LOG_INTERVAL {
                    if dropped_pin
                        + deferred_no_host
                        + dropped_sig
                        + dropped_gen_rev
                        + dropped_decode
                        + dropped_limits
                        + dropped_aead
                        > 0
                    {
                        log::info!(
                            "presence gate: dropped_pin={dropped_pin} deferred_no_host={deferred_no_host} dropped_sig={dropped_sig} dropped_gen_rev={dropped_gen_rev} dropped_decode={dropped_decode} dropped_limits={dropped_limits} dropped_aead={dropped_aead} (last ~5s)"
                        );
                    }
                    dropped_pin = 0;
                    deferred_no_host = 0;
                    dropped_sig = 0;
                    dropped_gen_rev = 0;
                    dropped_limits = 0;
                    dropped_decode = 0;
                    dropped_aead = 0;
                    last_gate_log = Instant::now();
                }
            }
        })
        .context("spawn presence thread")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemy_protocol::wire_crypto::{generate_signing_key, public_key_bytes, sign_presence};
    use alchemy_protocol::{PresenceAssignment, USER_ROOT_ENTITY_FIRST};

    fn signed_presence(
        key: &alchemy_protocol::wire_crypto::SigningKey,
        gen: u64,
        rev: u64,
        sub: &str,
        entity_id: u32,
    ) -> PresenceState {
        let mut state = PresenceState {
            protocol_pin: PROTOCOL_PIN.to_string(),
            revision: rev,
            host_generation: gen,
            assignments: vec![PresenceAssignment {
                sub: sub.to_string(),
                entity_id,
                session_pub: Vec::new(),
            }],
            host_sig: Vec::new(),
        };
        sign_presence(key, &mut state);
        state
    }

    #[test]
    fn resolve_local_user_root_matches_sub_only() {
        let key = generate_signing_key();
        let state = signed_presence(&key, 1, 1, "alice", USER_ROOT_ENTITY_FIRST);
        assert_eq!(
            resolve_local_user_root(&state, "alice"),
            Some(USER_ROOT_ENTITY_FIRST)
        );
        assert_eq!(resolve_local_user_root(&state, "bob"), None);
        assert_eq!(resolve_local_user_root(&state, ""), None);
    }

    #[test]
    fn pending_slot_keeps_latest_and_drains_for_matching_room_epoch() {
        let host_key = generate_signing_key();
        let host_pub = public_key_bytes(&host_key);
        let mut slot = PendingPresenceSlot::default();
        let s1 = signed_presence(&host_key, 1, 1, "alice", USER_ROOT_ENTITY_FIRST);
        let s2 = signed_presence(&host_key, 1, 2, "alice", USER_ROOT_ENTITY_FIRST + 1);
        slot.stash(7, s1);
        slot.stash(7, s2);
        let Some(drained) = slot.take_for_epoch(7) else {
            panic!("expected stashed presence for matching room_epoch");
        };
        assert_eq!((drained.room_epoch, drained.state.revision), (7, 2));
        assert!(slot.take_for_epoch(7).is_none());
        assert!(verify_presence(&host_pub, &drained.state).is_ok());
        let incoming = GenRev {
            host_generation: drained.state.host_generation,
            revision: drained.state.revision,
        };
        assert_eq!(
            decide_presence_gen_rev(Some(1), None, incoming),
            GenRevDecision::AcceptFirst
        );
        assert_eq!(
            resolve_local_user_root(&drained.state, "alice"),
            Some(USER_ROOT_ENTITY_FIRST + 1)
        );
    }

    #[test]
    fn pending_slot_discards_stale_room_epoch_and_supports_clear() {
        let host_key = generate_signing_key();
        let mut slot = PendingPresenceSlot::default();
        slot.stash(
            3,
            signed_presence(&host_key, 1, 1, "alice", USER_ROOT_ENTITY_FIRST),
        );
        assert!(slot.take_for_epoch(4).is_none());
        assert!(slot.take_for_epoch(3).is_none());
        slot.stash(
            5,
            signed_presence(&host_key, 1, 1, "alice", USER_ROOT_ENTITY_FIRST),
        );
        slot.clear();
        assert!(slot.take_for_epoch(5).is_none());
    }

    #[test]
    fn stashed_presence_with_wrong_host_key_is_rejected() {
        let real_host = generate_signing_key();
        let rogue_host = generate_signing_key();
        let mut slot = PendingPresenceSlot::default();
        slot.stash(
            1,
            signed_presence(&rogue_host, 1, 1, "alice", USER_ROOT_ENTITY_FIRST),
        );
        let Some(drained) = slot.take_for_epoch(1) else {
            panic!("expected stashed presence");
        };
        assert!(verify_presence(&public_key_bytes(&real_host), &drained.state).is_err());
    }
}
