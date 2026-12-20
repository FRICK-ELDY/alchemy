//! Zenoh input gate (`zenoh-input`) and liveliness watcher (`zenoh-liveliness`) threads.
//!
//! Guarantees: AEAD ceiling/open → decode/limits → Ed25519 session verify → bind/steady rate
//! limit → kick deny-list → capability mask → `is_finite` → Presence overlay; liveliness
//! Delete/Put schedules/cancels Presence reclaim.
//! Non-guarantees: physics tick consumption or Room frame publish.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use alchemy_protocol::decode_limits::{check_input, check_payload_bytes, WireClass};
use alchemy_protocol::wire_aead::{self, AeadKind};
use alchemy_protocol::{
    input_buttons, liveliness_binding_from_key, liveliness_wildcard, InputEvent, Message,
};
use anyhow::{Context, Result};
use host_server::{intent_rate, metrics, room_aead, room_token, session};
use intent_rate::IntentRateLimiter;
use room_token::RoomTokenVerifier;
use session::SessionTable;
use zenoh::bytes::ZBytes;
use zenoh::sample::SampleKind;
use zenoh::Wait;

use crate::finite::{input_event_is_finite, sanitize_release_velocity};
use crate::kick_evict;
use crate::presence::{lock_or_fatal, PresenceIntents};

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_input_gate(
    session: zenoh::Session,
    input_key_expr: String,
    room_id: String,
    room_aead: room_aead::SharedRoomAead,
    verifier: Arc<RoomTokenVerifier>,
    presence: Arc<Mutex<PresenceIntents>>,
    sessions: Arc<Mutex<SessionTable>>,
    rate_limiter: Arc<Mutex<IntentRateLimiter>>,
    denied_subs: kick_evict::SharedDeniedSubs,
    host_metrics: Arc<metrics::HostMetrics>,
) -> Result<()> {
    let subscriber = session
        .declare_subscriber(input_key_expr.clone())
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_subscriber input failed: {e}"))?;

    thread::Builder::new()
        .name("zenoh-input".into())
        .spawn(move || {
            let _session = session;
            log::info!(
                "subscribed to {input_key_expr} (AEAD + session Ed25519 + optional Room Token bind + is_finite)"
            );
            // Gate counters live only on HostMetrics (`note_input_*`).
            // Scrape mode: 5s `input gate:` delta here. TimingLog: no timer — `input_timing` owns it.
            // Requires `maybe_spawn_from_env` before this thread starts so
            // `duration_logger_active` is already set; otherwise both logs fire.
            let mut gate_log = (!host_metrics.duration_logger_active()).then(|| {
                (metrics::InputGateSnapshot::default(), Instant::now())
            });
            while let Ok(sample) = subscriber.recv() {
                let sample_started = Instant::now();
                // x003b: early drops must still reach the interval aggregate log below.
                'sample: {
                    let bytes: ZBytes = sample.payload().clone();
                    // x0069: ciphertext ceiling before open; plaintext limits after.
                    if let Err(err) =
                        wire_aead::check_aead_envelope_bytes(AeadKind::Input, bytes.len())
                    {
                        host_metrics.note_input_dropped_limits();
                        log::warn!("drop InputEvent: {err}");
                        break 'sample;
                    }
                    let envelope = bytes.to_bytes();
                    let payload = match room_aead::open_shared(
                        &room_aead,
                        &room_id,
                        AeadKind::Input,
                        envelope.as_ref(),
                    ) {
                        Ok(pt) => pt,
                        Err(err) => {
                            host_metrics.note_input_dropped_aead();
                            log::warn!("drop InputEvent: AEAD: {err}");
                            break 'sample;
                        }
                    };
                    if let Err(err) = check_payload_bytes(WireClass::Input, payload.len()) {
                        host_metrics.note_input_dropped_limits();
                        log::warn!("drop InputEvent: {err}");
                        break 'sample;
                    }
                    match InputEvent::decode(payload.as_ref()) {
                        Ok(event) => {
                            if let Err(err) = check_input(&event) {
                                host_metrics.note_input_dropped_limits();
                                log::warn!("drop InputEvent: {err}");
                                break 'sample;
                            }
                            let now = Instant::now();
                            let is_bind = !event.room_token.is_empty();
                            // x0040: Ed25519 first; rate never runs on forged sig.
                            // Bind: rates alone → JWT/sessions → rates (ok: refund);
                            //   fail: nested sessions→rates for is_bound+forget (x009c).
                            // Steady: sessions (evaluate) → rates → sessions (commit).
                            // Leave/reclaim later: sessions then rates (never rates→sessions).
                            if let Err(err) = SessionTable::verify_intent_sig(&event) {
                                host_metrics.note_input_dropped_auth();
                                log::warn!("drop InputEvent: session/auth: {err:#}");
                                break 'sample;
                            }
                            let auth = if is_bind {
                                // rates-only: atomic soft-global + per-session_pub (Leave NOT exempt).
                                {
                                    let mut rates = lock_or_fatal(&rate_limiter, "intent_rate");
                                    if !rates.allow_bind(&event.session_pub, now) {
                                        host_metrics.note_input_dropped_rate();
                                        break 'sample;
                                    }
                                }
                                let evaluated = {
                                    let table = lock_or_fatal(&sessions, "sessions");
                                    table.evaluate_bind(&event, verifier.as_ref())
                                };
                                match evaluated {
                                    Ok(pending) => {
                                        if kick_evict::is_denied(&denied_subs, &pending.sub) {
                                            // rates already charged for bind; refund global.
                                            let mut rates =
                                                lock_or_fatal(&rate_limiter, "intent_rate");
                                            rates.refund_bind_global(now);
                                            Err(anyhow::anyhow!(
                                                "sub_denied (kick); sub={}",
                                                pending.sub
                                            ))
                                        } else {
                                            let (sub, jti, caps, removed) = {
                                                let mut table =
                                                    lock_or_fatal(&sessions, "sessions");
                                                // `removed` excludes the pub just bound.
                                                table.commit_bind(&event, pending)
                                            };
                                            // x007a: Room Token jti correlation (same key as world/relay).
                                            log::info!("bind ok: sub={sub} room_jti={jti}");
                                            // sessions then rates: refund global + GC other pubs.
                                            let mut rates =
                                                lock_or_fatal(&rate_limiter, "intent_rate");
                                            rates.refund_bind_global(now);
                                            rates.forget_session_pubs(&removed);
                                            Ok((sub, jti, caps))
                                        }
                                    }
                                    Err(err) => {
                                        // Nested lock order: sessions → rates. Hold sessions
                                        // across is_bound + after_bind_jwt_fail so a concurrent
                                        // commit_bind cannot race the forget (x009c).
                                        {
                                            let table = lock_or_fatal(&sessions, "sessions");
                                            let is_bound = table.is_bound(&event.session_pub);
                                            let mut rates =
                                                lock_or_fatal(&rate_limiter, "intent_rate");
                                            rates.after_bind_jwt_fail(
                                                &event.session_pub,
                                                is_bound,
                                            );
                                        }
                                        Err(err)
                                    }
                                }
                            } else {
                                // sessions → rates → sessions (rate drop skips commit).
                                let evaluated = {
                                    let table = lock_or_fatal(&sessions, "sessions");
                                    table.evaluate_steady(&event)
                                };
                                match evaluated {
                                    Ok(pending) => {
                                        if kick_evict::is_denied(&denied_subs, &pending.sub) {
                                            Err(anyhow::anyhow!(
                                                "sub_denied (kick); sub={}",
                                                pending.sub
                                            ))
                                        } else {
                                            {
                                                let mut rates =
                                                    lock_or_fatal(&rate_limiter, "intent_rate");
                                                if !rates.allow_steady(
                                                    event.leave,
                                                    &pending.sub,
                                                    now,
                                                ) {
                                                    host_metrics.note_input_dropped_rate();
                                                    break 'sample;
                                                }
                                            }
                                            let mut table = lock_or_fatal(&sessions, "sessions");
                                            table.commit_steady(&event, pending)
                                        }
                                    }
                                    Err(err) => Err(err),
                                }
                            };
                            match auth {
                                Ok((sub, jti, caps)) => {
                                    // #405: kick deny-list — drop even if AEAD prev grace still opens.
                                    if kick_evict::is_denied(&denied_subs, &sub) {
                                        host_metrics.note_input_dropped_auth();
                                        {
                                            let mut guard = lock_or_fatal(&presence, "presence");
                                            let _ = guard.reclaim_sub(&sub, "kick");
                                        }
                                        let removed = {
                                            let mut table = lock_or_fatal(&sessions, "sessions");
                                            table.remove_by_sub(&sub)
                                        };
                                        {
                                            let mut rates =
                                                lock_or_fatal(&rate_limiter, "intent_rate");
                                            rates.forget_sub(&sub);
                                            rates.forget_session_pubs(&removed);
                                        }
                                        log::warn!(
                                            "drop InputEvent: sub_denied (kick); sub={sub}"
                                        );
                                        break 'sample;
                                    }
                                    let mut event = event;
                                    alchemy_protocol::sim_capability::mask_intent(caps, &mut event);
                                    if event.leave {
                                        let mut guard = lock_or_fatal(&presence, "presence");
                                        if guard.reclaim_sub(&sub, "leave").is_some() {
                                            host_metrics.note_input_leave();
                                        }
                                        drop(guard);
                                        let removed = {
                                            let mut table = lock_or_fatal(&sessions, "sessions");
                                            table.remove_by_sub(&sub)
                                        };
                                        let mut rates =
                                            lock_or_fatal(&rate_limiter, "intent_rate");
                                        rates.forget_sub(&sub);
                                        rates.forget_session_pubs(&removed);
                                    } else if !input_event_is_finite(&event) {
                                        host_metrics.note_input_dropped_finite();
                                        log::warn!(
                                            "drop InputEvent: non-finite move_*=({:.3},{:.3},{:.3})",
                                            event.move_x,
                                            event.move_y,
                                            event.move_z
                                        );
                                    } else {
                                        sanitize_release_velocity(&mut event);
                                        let mut guard = lock_or_fatal(&presence, "presence");
                                        match guard.assign_or_lookup(&sub, &jti, Instant::now()) {
                                            Some(slot) => {
                                                // x014d: Ed25519-verified key currently bound for
                                                // this sub (one pub per sub); announce via Presence.
                                                guard.record_session_pub(slot, &event.session_pub);
                                                let overlay = &mut guard.by_slot[slot];
                                                overlay.x = event.move_x;
                                                overlay.y = event.move_y;
                                                overlay.z = event.move_z;
                                                overlay.active = true;
                                                overlay.grab =
                                                    (event.buttons & input_buttons::GRAB) != 0;
                                                overlay.grab_entity_id = event.grab_entity_id;
                                                overlay.aim_x = event.aim_x;
                                                overlay.aim_y = event.aim_y;
                                                overlay.aim_z = event.aim_z;
                                                overlay.grab_rot = [
                                                    event.grab_rot_x,
                                                    event.grab_rot_y,
                                                    event.grab_rot_z,
                                                    event.grab_rot_w,
                                                ];
                                                // Wire ack = applied overlay seq (not SessionBinding.last_seq).
                                                overlay.applied_intent_seq = event.intent_seq;
                                                overlay.release_vx = event.release_vx;
                                                overlay.release_vy = event.release_vy;
                                                overlay.release_vz = event.release_vz;
                                                overlay.release_wx = event.release_wx;
                                                overlay.release_wy = event.release_wy;
                                                overlay.release_wz = event.release_wz;
                                                host_metrics.note_input_accepted();
                                            }
                                            None => {
                                                guard.dropped_full += 1;
                                                host_metrics.note_input_dropped_full();
                                                let max = guard.slot_count();
                                                log::warn!(
                                                    "drop InputEvent: presence full (max {max}); sub={sub}"
                                                );
                                            }
                                        }
                                    }
                                }
                                Err(err) => {
                                    host_metrics.note_input_dropped_auth();
                                    log::warn!("drop InputEvent: session/auth: {err:#}");
                                }
                            }
                        }
                        Err(err) => {
                            host_metrics.note_input_dropped_auth();
                            log::warn!("drop InputEvent: decode failed: {err}");
                        }
                    }
                } // 'sample
                let sample_us = sample_started.elapsed().as_micros() as u64;
                host_metrics.observe_input_duration_us(sample_us);
                if let Some((last_gate, last_log)) = gate_log.as_mut() {
                    if last_log.elapsed() >= Duration::from_secs(5) {
                        let totals = host_metrics.input_gate_snapshot();
                        let delta = totals.saturating_delta(*last_gate);
                        *last_gate = totals;
                        log::info!(
                            "input gate: accepted={} leaves={} dropped_auth={} dropped_non_finite={} dropped_limits={} dropped_aead={} dropped_rate={} dropped_full={} accepted_total={} dropped_aead_total={} dropped_auth_total={} dropped_full_total={} (last ~5s)",
                            delta.accepted,
                            delta.leaves,
                            delta.dropped_auth,
                            delta.dropped_finite,
                            delta.dropped_limits,
                            delta.dropped_aead,
                            delta.dropped_rate,
                            delta.dropped_full,
                            totals.accepted,
                            totals.dropped_aead,
                            totals.dropped_auth,
                            totals.dropped_full,
                        );
                        *last_log = Instant::now();
                    }
                }
            }
        })
        .context("spawn input thread")?;
    Ok(())
}

pub(crate) fn spawn_liveliness_watcher(
    session: zenoh::Session,
    room_id: &str,
    wire_cap: &str,
    presence: Arc<Mutex<PresenceIntents>>,
) -> Result<()> {
    let key = liveliness_wildcard(room_id, wire_cap);
    let subscriber = session
        .liveliness()
        .declare_subscriber(key.clone())
        .history(true)
        .wait()
        .map_err(|e| anyhow::anyhow!("declare_subscriber liveliness failed: {e}"))?;

    thread::Builder::new()
        .name("zenoh-liveliness".into())
        .spawn(move || {
            let _session = session;
            log::info!("subscribed to liveliness {key}");
            while let Ok(sample) = subscriber.recv() {
                let key_str = sample.key_expr().as_str();
                let Some((sub, jti)) = liveliness_binding_from_key(key_str) else {
                    if sample.kind() == SampleKind::Delete {
                        log::warn!("liveliness Delete: unparseable key={key_str}");
                    }
                    continue;
                };
                let mut guard = lock_or_fatal(&presence, "presence");
                match sample.kind() {
                    SampleKind::Delete => {
                        let _ = guard.schedule_liveliness_reclaim(sub, jti, Instant::now());
                    }
                    SampleKind::Put => {
                        let _ = guard.cancel_liveliness_reclaim_on_put(sub, jti);
                    }
                }
            }
        })
        .context("spawn liveliness thread")?;
    Ok(())
}
