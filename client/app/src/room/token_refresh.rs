//! Background access / Room Token refresh (~80% TTL) and `room_key_epoch` probe worker.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::api::auth;
use crate::api::jwt_sub;
use crate::api::world_token;
use crate::scene::SharedState;

use super::join::install_host_inventory_token;

const TOKEN_REFRESH_POLL: Duration = Duration::from_secs(5);

/// Sleep until the next access/room/epoch-probe deadline, capped at [`TOKEN_REFRESH_POLL`].
/// Joined+pending wakes at `pending_retry` (backoff) or soon if unset — epoch probe is
/// ignored while pending so a past-due `probe_at` cannot pin the loop at 50ms.
fn token_refresh_wait(shared: &SharedState) -> Duration {
    let now = Instant::now();
    // pending_rotate suppresses `epoch_probe_due`; keep wait on the same gate.
    if shared.has_pending_intent_session_joined() {
        return match shared.pending_retry_not_before() {
            Some(t) if t > now => t
                .saturating_duration_since(now)
                .min(TOKEN_REFRESH_POLL)
                .max(Duration::from_millis(50)),
            _ => Duration::from_millis(50),
        };
    }
    let Ok(gate) = shared.auth.lock() else {
        return TOKEN_REFRESH_POLL;
    };
    let mut wait = TOKEN_REFRESH_POLL;
    for deadline in [gate.access_deadline, gate.room_deadline]
        .into_iter()
        .flatten()
    {
        if deadline <= now {
            return Duration::from_millis(50);
        }
        wait = wait.min(deadline.saturating_duration_since(now));
    }
    drop(gate);
    if let Ok(slot) = shared.room_key_epoch_probe_at.lock() {
        if let Some(t) = *slot {
            if t <= now {
                return Duration::from_millis(50);
            }
            wait = wait.min(t.saturating_duration_since(now));
        }
    }
    wait.max(Duration::from_millis(50))
}

/// Background access + Room Token refresh at ~80% TTL (x0021 P1-1).
pub(crate) fn spawn_token_refresh(shared: Arc<SharedState>) -> Result<()> {
    thread::Builder::new()
        .name("token-refresh".into())
        .spawn(move || {
            log::info!(
                "token refresh loop (poll cap {}s; due deadlines wake sooner)",
                TOKEN_REFRESH_POLL.as_secs()
            );
            loop {
                thread::sleep(token_refresh_wait(&shared));
                let now = Instant::now();

                let need_access = shared
                    .auth
                    .lock()
                    .ok()
                    .and_then(|g| g.access_deadline.map(|d| now >= d))
                    .unwrap_or(false);
                if need_access {
                    let auth_epoch = shared.auth_work_epoch();
                    let auth_url = shared.get_auth_url();
                    if crate::prefs::operator::load().is_auto_resend_blocked_for(&auth_url) {
                        log::warn!(
                            "access token auto-refresh halted for {auth_url}: operator_id mismatch"
                        );
                        if let Ok(mut gate) = shared.auth.lock() {
                            gate.refresh_token = None;
                            gate.access_deadline = None;
                        }
                        continue;
                    }
                    let refresh_token = shared
                        .auth
                        .lock()
                        .ok()
                        .and_then(|g| g.refresh_token.clone());
                    match refresh_token {
                        Some(rt) => match auth::refresh(&auth_url, &rt) {
                            Ok(session) => {
                                if !shared.auth_work_is_current(auth_epoch)
                                    || crate::prefs::operator::load()
                                        .is_auto_resend_blocked_for(&auth_url)
                                {
                                    log::info!(
                                        "discarding stale access refresh for {auth_url} after logout/switch/mismatch"
                                    );
                                    continue;
                                }
                                let rotated = session.refresh_token.clone();
                                // Release auth lock before IPC retry (timeouts can block seconds).
                                let push = if let Ok(mut gate) = shared.auth.lock() {
                                    if !shared.auth_work_is_current(auth_epoch) {
                                        None
                                    } else {
                                        gate.apply_auth_session(session);
                                        gate.access_token
                                            .clone()
                                            .zip(gate.access_expires_in_remaining())
                                    }
                                } else {
                                    None
                                };
                                if let Some((tok, exp)) = push {
                                    shared.host_supervisor.push_access_token_retry(&tok, exp);
                                    // x00cf / s-965: rotate vault secret scoped to auth_url;
                                    // failure or mismatch drops remember-me (session continues).
                                    if let Some(new_rt) = rotated {
                                        crate::prefs::operator::sync_rotated_refresh_for_auth_url(
                                            &auth_url,
                                            &new_rt,
                                            &crate::api::refresh_vault::OsRefreshVault,
                                        );
                                    }
                                    log::info!("access token refreshed");
                                }
                            }
                            Err(err) => {
                                log::warn!("access token refresh failed: {err:#}");
                                if shared.auth_work_is_current(auth_epoch)
                                    && !crate::prefs::operator::load()
                                        .is_auto_resend_blocked_for(&auth_url)
                                {
                                    if let Ok(mut gate) = shared.auth.lock() {
                                        if shared.auth_work_is_current(auth_epoch) {
                                            // Back off one poll interval to avoid tight failure loops.
                                            gate.access_deadline = Some(now + TOKEN_REFRESH_POLL);
                                        }
                                    }
                                }
                            }
                        },
                        None => {
                            // No refresh_token (e.g. silent env JWT): stop trying access refresh.
                            if let Ok(mut gate) = shared.auth.lock() {
                                gate.access_deadline = None;
                            }
                        }
                    }
                }

                shared.clear_pending_if_not_joined();

                let joined = shared
                    .auth
                    .lock()
                    .ok()
                    .map(|g| g.is_joined())
                    .unwrap_or(false);
                let pending_rotate = joined && shared.has_pending_intent_session_joined();
                let pending_due = pending_rotate
                    && shared
                        .pending_retry_not_before()
                        .map(|t| now >= t)
                        .unwrap_or(true);
                // Keep probe out of the past while pending so wait stays on pending_retry only.
                if pending_rotate && shared.room_key_epoch_probe_due(now) {
                    shared.schedule_room_key_epoch_probe(crate::scene::ROOM_KEY_EPOCH_PROBE);
                }
                let room_due = joined
                    && shared
                        .auth
                        .lock()
                        .ok()
                        .map(|g| g.room_deadline.map(|d| now >= d).unwrap_or(false))
                        .unwrap_or(false);
                // Epoch probe must not bypass pending Intent backoff (same as soft TTL).
                let epoch_probe_due =
                    joined && !pending_rotate && shared.room_key_epoch_probe_due(now);
                // pending backoff must not be bypassed by TTL; during backoff only live refresh.
                let need_room = pending_due || room_due || epoch_probe_due;
                if need_room {
                    // Past-due probe left scheduled → token_refresh_wait sticks at 50ms.
                    let rearm_epoch_probe_if_due = || {
                        if epoch_probe_due {
                            shared.schedule_room_key_epoch_probe(TOKEN_REFRESH_POLL);
                        }
                    };
                    // x00d2: epoch-only probe uses Room Token GET (no `/tokens` reissue).
                    if epoch_probe_due && !room_due && !pending_due {
                        let room_tok = shared
                            .auth
                            .lock()
                            .ok()
                            .and_then(|g| g.room_token.clone());
                        let Some(room_tok) = room_tok else {
                            shared.schedule_room_key_epoch_probe(TOKEN_REFRESH_POLL);
                            continue;
                        };
                        let world_url = shared.get_world_url();
                        match world_token::fetch_room_key_epoch(
                            &world_url,
                            shared.get_room_id().as_ref(),
                            &room_tok,
                        ) {
                            Ok(epoch)
                                if !shared.key_stale()
                                    && (epoch == shared.room_key_epoch()
                                        || shared.pending_room_aead_epoch() == Some(epoch)) =>
                            {
                                // x00d5: pending epoch already matches world — no /tokens flood.
                                shared.schedule_room_key_epoch_probe(
                                    crate::scene::ROOM_KEY_EPOCH_PROBE,
                                );
                                log::debug!(
                                    "room_key_epoch probe: unchanged epoch={epoch}; skip Token rotate"
                                );
                                continue;
                            }
                            Ok(epoch) => {
                                log::info!(
                                    "room_key_epoch probe: world epoch={epoch} live={}; refresh Token",
                                    shared.room_key_epoch()
                                );
                                // Fall through to `/tokens` with access JWT below.
                            }
                            Err(err) => {
                                log::warn!("room_key_epoch probe failed: {err:#}; try Token refresh");
                                // Fall through — soft-fail to legacy Token path.
                            }
                        }
                    }
                    let access = shared.auth.lock().ok().and_then(|g| {
                        if g.is_joined() {
                            g.access_token.clone()
                        } else {
                            None
                        }
                    });
                    let Some(access) = access else {
                        if pending_due {
                            shared.note_pending_token_failure();
                        } else if let Ok(mut gate) = shared.auth.lock() {
                            gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                        }
                        rearm_epoch_probe_if_due();
                        continue;
                    };
                    // Lock order for pub reads: auth → intent → pending (helpers).
                    // pending_due → pending key; else (TTL during backoff) → live key only.
                    let (session_pub_b64, for_pending) = if pending_due {
                        if let Some(b64) = shared.pending_session_pub_b64_if_joined() {
                            (b64, true)
                        } else if let Some(b64) = shared.live_session_pub_b64_if_joined() {
                            (b64, false)
                        } else {
                            if let Ok(mut gate) = shared.auth.lock() {
                                gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                            }
                            rearm_epoch_probe_if_due();
                            continue;
                        }
                    } else if let Some(b64) = shared.live_session_pub_b64_if_joined() {
                        (b64, false)
                    } else {
                        if let Ok(mut gate) = shared.auth.lock() {
                            gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                        }
                        rearm_epoch_probe_if_due();
                        continue;
                    };
                    // Guest refresh: re-issue Room Token. New CSR only when the bus is down —
                    // mid-flight PEM rewrite is unnecessary for epoch probes and can churn
                    // liveliness; soft-TTL PEMs apply on next open / Leave→Join (x0068).
                    let bus_up = shared.room_bus_started.load(Ordering::SeqCst);
                    let (csr_pem, eph_key) = if !bus_up && zenoh_connect::should_request_world_mtls()
                    {
                        match zenoh_connect::EphemeralMtlsIdentity::generate() {
                            Ok(eph) => (
                                Some(eph.csr_pem.clone()),
                                Some(eph.private_key_pem().to_string()),
                            ),
                            Err(err) => {
                                log::warn!("guest refresh CSR failed: {err:#}");
                                (None, None)
                            }
                        }
                    } else {
                        (None, None)
                    };
                    let world_url = shared.get_world_url();
                    let refresh_host_inventory = shared
                        .auth
                        .lock()
                        .ok()
                        .is_some_and(|g| g.host_room_token.is_some());
                    match world_token::fetch_room_token(
                        &world_url,
                        shared.get_room_id().as_ref(),
                        &access,
                        &session_pub_b64,
                        csr_pem.as_deref(),
                        "guest",
                    ) {
                        Ok(guest) => {
                            // Epoch probe only: same epoch → do not rotate Room Token jti /
                            // liveliness (was reclaiming Presence every ~15s).
                            let probe_only = epoch_probe_due && !room_due && !pending_due;
                            if probe_only
                                && guest.room_key_epoch == shared.room_key_epoch()
                                && !shared.key_stale()
                            {
                                let _ = shared.note_room_aead_from_refresh(
                                    guest.room_key,
                                    guest.room_key_epoch,
                                );
                                shared.schedule_room_key_epoch_probe(
                                    crate::scene::ROOM_KEY_EPOCH_PROBE,
                                );
                                log::debug!(
                                    "room_key_epoch probe: unchanged epoch={}; skip Token rotate",
                                    guest.room_key_epoch
                                );
                                continue;
                            }
                            // Live bus: skip disk PEM rewrite (CSR already omitted when bus_up).
                            // Soft/hard TTL PEMs apply on next open / Leave→Join / mtls_reopen.
                            if !bus_up {
                                match zenoh_connect::apply_world_mtls_or_allocate(
                                    guest.mtls.as_ref().map(|m| m.client_cert_pem.as_str()),
                                    eph_key.as_deref(),
                                    &guest.wire_cap,
                                    "guest",
                                    &guest.allocation_token,
                                    guest
                                        .mtls
                                        .as_ref()
                                        .map(|m| m.expires_at.as_str())
                                        .filter(|s| !s.is_empty()),
                                ) {
                                    Ok(Some(id)) => {
                                        shared
                                            .mtls_reopen_pending
                                            .store(true, Ordering::SeqCst);
                                        log::info!(
                                            "guest refresh mTLS cn={} soft_ttl={}s (mtls_reopen_pending)",
                                            id.cn,
                                            id.expires_in
                                        );
                                    }
                                    Ok(None) => {}
                                    Err(err) => {
                                        log::warn!("guest refresh mTLS update failed: {err:#}");
                                    }
                                }
                            }
                            let local_sub = match jwt_sub::sub_unverified(&guest.token) {
                                Ok(s) => s,
                                Err(err) => {
                                    log::warn!("Room Token refresh: bad sub: {err:#}");
                                    if for_pending {
                                        shared.note_pending_token_failure();
                                    } else if let Ok(mut gate) = shared.auth.lock() {
                                        gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                                    }
                                    rearm_epoch_probe_if_due();
                                    continue;
                                }
                            };
                            let applied = if for_pending {
                                shared.commit_pending_session_with_token(
                                    &session_pub_b64,
                                    guest,
                                    local_sub,
                                )
                            } else {
                                shared.apply_room_token_if_session_matches(
                                    &session_pub_b64,
                                    guest,
                                    local_sub,
                                )
                            };
                            if applied {
                                log::info!(
                                    "Room Token {} (pending_rotate={for_pending})",
                                    if for_pending {
                                        "committed for host generation"
                                    } else {
                                        "refreshed; session rebind + liveliness pending"
                                    }
                                );
                                if refresh_host_inventory {
                                    if let Err(err) =
                                        install_host_inventory_token(&shared, &access)
                                    {
                                        log::warn!(
                                            "host inventory Token refresh failed: {err:#}"
                                        );
                                        if let Ok(mut gate) = shared.auth.lock() {
                                            gate.set_host_room_token(None);
                                        }
                                    }
                                }
                            } else {
                                log::info!(
                                    "discard Room Token fetch (session_pub no longer expected; pending={for_pending})"
                                );
                                shared.clear_pending_if_not_joined();
                                if for_pending && shared.has_pending_intent_session_joined() {
                                    shared.note_pending_token_failure();
                                } else if !for_pending {
                                    shared.force_room_token_refresh_soon();
                                    rearm_epoch_probe_if_due();
                                }
                            }
                        }
                        Err(err) => {
                            log::warn!("Room Token refresh failed: {err:#}");
                            if for_pending {
                                shared.note_pending_token_failure();
                            } else {
                                if let Ok(mut gate) = shared.auth.lock() {
                                    gate.room_deadline = Some(now + TOKEN_REFRESH_POLL);
                                }
                                rearm_epoch_probe_if_due();
                            }
                        }
                    }
                }
            }
        })
        .context("spawn token refresh")?;
    Ok(())
}
