//! Pure RoomKey AEAD refresh, pending grace, and commit transition logic (x007e / x00d5).
//!
//! Guarantees: monotonic epoch gating (fail-closed on backward epoch or gap > 1) and
//! lock-order-safe pure state transitions for dual-open seamless key rotation.
//! Non-guarantees: mutex locking or Zenoh wire I/O (see `shared_state::room_aead`).

use std::sync::Arc;
use std::time::{Duration, Instant};

/// Guest Room Token probe cadence for `room_key_epoch` (x007e; matches host ≈15s sync).
pub const ROOM_KEY_EPOCH_PROBE: Duration = Duration::from_secs(15);
/// Pending AEAD grace before hard KeyStale (x00d5; ≈ host `DEFAULT_PREV_GRACE` / Token TTL).
pub const PENDING_ROOM_AEAD_GRACE: Duration = Duration::from_secs(300);

/// Shared Room AEAD key bytes (x0069 / x00d5).
pub type RoomAeadKey = Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>;
/// Dual-open snapshot: `(current_key, current_epoch, prev, bus_generation)` (x00d5).
pub type RoomAeadOpenView = (RoomAeadKey, u64, Option<(RoomAeadKey, u64)>, u64);

/// Stashed next `(room_key, epoch)` while live AEAD still opens residual old ciphertext (x00d5).
#[derive(Clone, Debug)]
pub struct PendingRoomAead {
    pub key: RoomAeadKey,
    pub epoch: u64,
    pub deadline: Instant,
}

/// Decision for Token refresh vs live `(room_key, epoch)` (x007e / x00d5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefreshAeadAction {
    /// Same epoch, not KeyStale — sync live bytes.
    Commit,
    /// Token epoch advanced by exactly 1 — stash pending; dual-open until Manifest commit (x00d5).
    PreparePending,
    /// Hard stop — UI must Rejoin (grace fail, already KeyStale, or epoch gap > 1).
    KeyStale,
    /// Token epoch below live — refuse (monotonic fail-closed).
    IgnoreBackward,
    /// Already KeyStale and Token epoch equals live — do not clear via commit.
    /// (Lower epochs take [`IgnoreBackward`] first.)
    IgnoreWhileStale,
}

/// Pure refresh policy (x00d5): `+1` → PreparePending; hard-stale or gap `>1` → KeyStale.
pub(crate) fn refresh_aead_action(
    live_epoch: u64,
    token_epoch: u64,
    key_stale: bool,
) -> RefreshAeadAction {
    if token_epoch > live_epoch {
        if key_stale || token_epoch > live_epoch.saturating_add(1) {
            // Hard-stale, or skipped a generation (host current+prev only) — Rejoin.
            RefreshAeadAction::KeyStale
        } else {
            RefreshAeadAction::PreparePending
        }
    } else if token_epoch < live_epoch {
        RefreshAeadAction::IgnoreBackward
    } else if key_stale {
        RefreshAeadAction::IgnoreWhileStale
    } else {
        RefreshAeadAction::Commit
    }
}

/// Under `room_key` → `pending` lock order: install pending into live only when bus is up
/// and live key still present. Clears pending **after** copying the Arc (x00d5).
pub(crate) fn commit_pending_into_live(
    live_key: &mut Option<Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>>,
    pending: &mut Option<PendingRoomAead>,
    opened_epoch: u64,
    bus_started: bool,
) -> Option<(Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>, u64)> {
    if !bus_started || live_key.is_none() {
        return None;
    }
    let p = pending.as_ref()?;
    if p.epoch != opened_epoch {
        return None;
    }
    let key = Arc::clone(&p.key);
    let epoch = p.epoch;
    *live_key = Some(Arc::clone(&key));
    *pending = None;
    Some((key, epoch))
}

/// Under pending lock: if deadline passed, take pending and return its epoch (x00d5).
pub(crate) fn take_pending_if_grace_expired(
    pending: &mut Option<PendingRoomAead>,
    now: Instant,
) -> Option<u64> {
    match pending.as_ref() {
        Some(p) if now >= p.deadline => {
            let epoch = p.epoch;
            *pending = None;
            Some(epoch)
        }
        _ => None,
    }
}

/// Soft-TTL / Join live commit: drop pending unless it is **ahead** of `commit_epoch`
/// (delayed same-epoch response must not wipe a newer seamless stash · x00d5 §8).
pub(crate) fn clear_pending_unless_newer(pending: &mut Option<PendingRoomAead>, commit_epoch: u64) {
    let keep_newer = pending.as_ref().is_some_and(|p| p.epoch > commit_epoch);
    if !keep_newer {
        *pending = None;
    }
}
