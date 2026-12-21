//! Zenoh payload wire helpers: AEAD open/seal at the bus boundary + client wall clock.
//!
//! Guarantees:
//! - `open_zenoh_payload` / `open_zenoh_payload_into`: ciphertext size ceiling on `ZBytes::len`
//!   → contiguous copy → AEAD open; fail-closed **before** protobuf / signature checks (x003b).
//!   `open_zenoh_payload_into` reuses a caller-owned plaintext buffer and clears it on every
//!   error path (including size-limit rejection, AEAD failure, and `bus_generation` mismatch).
//! - Dual-open pending→live while seamless epoch switch is in flight (x00d5)
//! - `seal_zenoh_payload`: AEAD seal with pending (if any) else live `room_key` + `room_id` binding
//! - `bus_generation` snapshot: open/seal fail-closed if generation changes mid-call (x00d5).
//!   Bumped on pending commit / KeyStale / Leave / epoch-changing Join — **not** same-epoch
//!   soft-TTL `Commit` (that would drop frames on every Token refresh).
//!
//! Non-guarantees: protobuf decode, signature verification, decode-limit checks;
//! KeyStale overlay (callers). AEAD open failure rate-limits a Room Token refresh nudge so
//! guests detect host epoch rotate before FRAME_STALL (x007e).
//! `client_time_ms` is a best-effort wall clock.

use std::time::{SystemTime, UNIX_EPOCH};

use alchemy_protocol::wire_aead::{self, AeadKind};
use zenoh::bytes::ZBytes;

use crate::scene::SharedState;

pub(crate) fn client_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Ciphertext ceiling → contiguous copy → AEAD dual-open into caller-owned `out` → `opened_epoch`.
///
/// Fail-closed before protobuf / signature checks. `opened_epoch` is the key epoch that
/// decrypted (pending/current preferred over live/prev). `out` is cleared on every error path.
pub(crate) fn open_zenoh_payload_into(
    shared: &SharedState,
    kind: AeadKind,
    bytes: &ZBytes,
    out: &mut Vec<u8>,
) -> Result<u64, String> {
    open_zenoh_payload_into_with_hook(shared, kind, bytes, out, || {})
}

fn open_zenoh_payload_into_with_hook(
    shared: &SharedState,
    kind: AeadKind,
    bytes: &ZBytes,
    out: &mut Vec<u8>,
    after_open: impl FnOnce(),
) -> Result<u64, String> {
    out.clear();
    // Soft grace poll: pending deadline → hard KeyStale before open attempt.
    let _ = shared.poll_pending_room_aead_grace();

    if let Err(err) = wire_aead::check_aead_envelope_bytes(kind, bytes.len()) {
        return Err(err.to_string());
    }
    let (current_key, current_epoch, prev, gen) = shared
        .room_aead_open_view()
        .ok_or_else(|| "room_key missing".to_string())?;
    let envelope = bytes.to_bytes();
    let room_id = shared.get_room_id();
    let opened = wire_aead::open_into_current_or_prev(
        current_key.as_ref().as_slice(),
        current_epoch,
        prev.as_ref().map(|(k, e)| (k.as_ref().as_slice(), *e)),
        room_id.as_ref(),
        kind,
        envelope.as_ref(),
        out,
    );
    after_open();
    if shared.bus_generation() != gen {
        out.clear();
        return Err("bus_generation changed during open".to_string());
    }
    match opened {
        Ok(epoch) => Ok(epoch),
        Err(e) => {
            out.clear();
            // Host may have rotated ≈15s ahead of soft-TTL refresh; nudge Token so pending
            // or KeyStale fires before FRAME_STALL (x007e / x00d5).
            shared.nudge_room_token_refresh_after_aead_fail();
            Err(e.to_string())
        }
    }
}

/// Ciphertext ceiling → contiguous copy → AEAD dual-open → `(plaintext, opened_epoch)`.
/// Fail-closed before protobuf / signature checks. `opened_epoch` is the key epoch that
/// decrypted (pending/current preferred over live/prev).
pub(crate) fn open_zenoh_payload(
    shared: &SharedState,
    kind: AeadKind,
    bytes: &ZBytes,
) -> Result<(Vec<u8>, u64), String> {
    let mut out = Vec::new();
    let epoch = open_zenoh_payload_into(shared, kind, bytes, &mut out)?;
    Ok((out, epoch))
}

pub(crate) fn seal_zenoh_payload(
    shared: &SharedState,
    kind: AeadKind,
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    let (room_key, epoch, gen) = shared
        .room_aead_seal_view()
        .ok_or_else(|| "room_key missing".to_string())?;
    let sealed = wire_aead::seal(
        room_key.as_ref(),
        shared.get_room_id().as_ref(),
        epoch,
        kind,
        plaintext,
    )
    .map_err(|e| e.to_string())?;
    if shared.bus_generation() != gen {
        return Err("bus_generation changed during seal".to_string());
    }
    Ok(sealed)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use alchemy_protocol::wire_aead::{self, AeadKind, ROOM_KEY_LEN};
    use zenoh::bytes::ZBytes;

    use super::{open_zenoh_payload_into, open_zenoh_payload_into_with_hook};
    use crate::scene::SharedState;

    fn test_shared_with_key(room: &str, key: [u8; ROOM_KEY_LEN], epoch: u64) -> SharedState {
        let shared = SharedState::new_for_test();
        shared.set_room_id(Arc::from(room));
        shared.commit_room_aead(key, epoch);
        shared
    }

    #[test]
    fn dual_open_prefers_current_then_prev() -> Result<(), Box<dyn std::error::Error>> {
        let room = "room-x00d5";
        let old_key = [7u8; ROOM_KEY_LEN];
        let new_key = [9u8; ROOM_KEY_LEN];
        let old_ct = wire_aead::seal(&old_key, room, 3, AeadKind::Frame, b"old-frame")?;
        let new_ct = wire_aead::seal(&new_key, room, 4, AeadKind::Frame, b"new-frame")?;

        let shared = test_shared_with_key(room, old_key, 3);
        // Seamless pending stash: epoch 3 -> 4 puts epoch 4 in pending (current) and 3 in live (prev).
        assert!(!shared.note_room_aead_from_refresh(new_key, 4));

        let mut buf = Vec::with_capacity(64);
        let epoch =
            open_zenoh_payload_into(&shared, AeadKind::Frame, &ZBytes::from(new_ct), &mut buf)
                .map_err(|e| format!("new opens with pending/current: {e}"))?;
        assert_eq!(epoch, 4);
        assert_eq!(buf, b"new-frame");

        let epoch =
            open_zenoh_payload_into(&shared, AeadKind::Frame, &ZBytes::from(old_ct), &mut buf)
                .map_err(|e| format!("old opens with live/prev: {e}"))?;
        assert_eq!(epoch, 3);
        assert_eq!(buf, b"old-frame");
        Ok(())
    }

    #[test]
    fn after_commit_style_single_key_rejects_old_and_clears_buffer(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let room = "room-x00d5";
        let old_key = [7u8; ROOM_KEY_LEN];
        let new_key = [9u8; ROOM_KEY_LEN];
        let old_ct = wire_aead::seal(&old_key, room, 3, AeadKind::Frame, b"old-frame")?;

        let shared = test_shared_with_key(room, new_key, 4);
        let mut buf = b"stale-plaintext".to_vec();
        let err =
            open_zenoh_payload_into(&shared, AeadKind::Frame, &ZBytes::from(old_ct), &mut buf);
        assert!(err.is_err(), "old ciphertext must fail without prev");
        assert!(
            buf.is_empty(),
            "plaintext buffer must be cleared on AEAD failure"
        );
        Ok(())
    }

    #[test]
    fn open_into_rejects_oversize_envelope_and_clears_buffer() {
        let room = "room-limit";
        let shared = test_shared_with_key(room, [5u8; ROOM_KEY_LEN], 1);
        let oversize = vec![0u8; wire_aead::max_aead_envelope_bytes(AeadKind::Frame) + 1];
        let mut buf = b"previous-frame".to_vec();
        let err =
            open_zenoh_payload_into(&shared, AeadKind::Frame, &ZBytes::from(oversize), &mut buf);
        assert!(
            err.is_err(),
            "oversize envelope must be rejected fail-closed"
        );
        assert!(
            buf.is_empty(),
            "buffer must be cleared on size-limit failure"
        );
    }

    #[test]
    fn open_into_rejects_bus_generation_mismatch_and_clears_buffer(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let room = "room-gen";
        let key = [3u8; ROOM_KEY_LEN];
        let shared = test_shared_with_key(room, key, 2);
        let ct = wire_aead::seal(&key, room, 2, AeadKind::Frame, b"secret-frame")?;
        let mut buf = Vec::new();
        let err = open_zenoh_payload_into_with_hook(
            &shared,
            AeadKind::Frame,
            &ZBytes::from(ct),
            &mut buf,
            || shared.bump_bus_generation(),
        );
        assert!(
            err.is_err(),
            "bus_generation change mid-open must fail-closed"
        );
        assert!(
            buf.is_empty(),
            "plaintext buffer must be cleared when bus_generation changes mid-open"
        );
        Ok(())
    }

    #[test]
    fn open_into_nudges_token_refresh_on_aead_failure() -> Result<(), Box<dyn std::error::Error>> {
        let room = "room-nudge";
        let key = [11u8; ROOM_KEY_LEN];
        let wrong_key = [12u8; ROOM_KEY_LEN];
        let shared = test_shared_with_key(room, key, 1);
        let future_deadline = Instant::now() + Duration::from_secs(300);
        {
            let Ok(mut auth) = shared.auth.lock() else {
                panic!("auth lock poisoned");
            };
            auth.room_token = Some("joined-token".to_string());
            auth.room_deadline = Some(future_deadline);
        }
        let bad_ct = wire_aead::seal(&wrong_key, room, 1, AeadKind::Frame, b"frame")?;
        let mut buf = b"prior".to_vec();
        let err =
            open_zenoh_payload_into(&shared, AeadKind::Frame, &ZBytes::from(bad_ct), &mut buf);
        assert!(err.is_err());
        assert!(buf.is_empty());
        let Ok(auth) = shared.auth.lock() else {
            panic!("auth lock poisoned");
        };
        let Some(nudged) = auth.room_deadline else {
            panic!("room_deadline should be set after AEAD failure nudge");
        };
        assert!(
            nudged < future_deadline,
            "AEAD failure must pull room_deadline forward to trigger Token refresh"
        );
        Ok(())
    }
}
