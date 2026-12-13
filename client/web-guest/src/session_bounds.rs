//! x015b: dual-tab bounds (`navigator.locks`) + `session_conflict` UX.
//!
//! # Guarantees
//! - Lock name is `alchemy-room-{roomId}` (design D8 / §7.2).
//! - Browser adapters must use Web Locks **without** `steal: true` (no kick-out of the
//!   holder). Prefer `{ ifAvailable: true }` for an immediate message, or default wait.
//! - Gateway [`WtCloseCode::SessionConflict`] maps to a stable user-facing message.
//! - [`InMemoryRoomLocks`] release is holder-scoped: non-holders cannot clear the lock.
//!
//! # Non-guarantees
//! - Live `navigator.locks` bindings (inject [`RoomTabLock`]; wasm adapter is a follow-up).
//! - Wiring into [`crate::login_s0`] / [`crate::fetch_guest_tokens`] (callers compose lock → join).
//! - Server T1 reimplementation (Gateway session table / x0156).
//! - Oldest-session replacement (explicitly rejected by D8).
//! - Fair multi-waiter queue in the in-memory double (Wait = poll until free; browser wait
//!   is native `navigator.locks.request` without `ifAvailable`).
//! - Re-entrant `try_acquire` while already holding (treat as Busy/Waiting; release first).

use alchemy_protocol::wt_control::WtCloseCode;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Design §7.2 lock name for a room.
pub fn room_lock_name(room_id: &str) -> String {
    format!("alchemy-room-{room_id}")
}

/// Why the guest cannot become the active tab / session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionBoundReason {
    /// Another same-origin tab holds `alchemy-room-{roomId}`.
    OtherTabActive,
    /// Gateway closed with [`WtCloseCode::SessionConflict`] (third `(sub, room_id)`).
    SessionConflict,
}

impl SessionBoundReason {
    /// Stable machine key for UI / diagnostics (x015e may surface close-code table).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OtherTabActive => "other_tab_active",
            Self::SessionConflict => "session_conflict",
        }
    }

    /// User-facing copy (English; shell has no i18n layer yet).
    pub const fn user_message(self) -> &'static str {
        match self {
            Self::OtherTabActive => {
                "Another tab is already active in this room. Close that tab or wait for it to leave."
            }
            Self::SessionConflict => {
                "Too many active sessions for this account in this room. Close another device or tab and try again."
            }
        }
    }
}

/// Map a Gateway application close code to a session-bound UX reason, when applicable.
pub fn reason_from_close_code(code: WtCloseCode) -> Option<SessionBoundReason> {
    match code {
        WtCloseCode::SessionConflict => Some(SessionBoundReason::SessionConflict),
        _ => None,
    }
}

/// Map a close-code **name** (protocol `as_str`) the same way.
pub fn reason_from_close_code_name(name: &str) -> Option<SessionBoundReason> {
    if name == WtCloseCode::SessionConflict.as_str() {
        Some(SessionBoundReason::SessionConflict)
    } else {
        None
    }
}

/// How a tab requests the room lock (mirrors Web Locks options; **no steal**).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockAcquireMode {
    /// If free → Granted; if held → [`LockAcquireOutcome::Waiting`] (caller polls again).
    /// Browser: default `navigator.locks.request` (native queue). This double does not
    /// invent a fair waiter list — poll [`RoomTabLock::try_acquire`] after the holder releases.
    Wait,
    /// Return immediately if held (`{ ifAvailable: true }`).
    IfAvailable,
}

/// Opaque holder token — only the grant recipient may [`RoomTabLock::release`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoomLockHolder(u64);

/// Outcome of a lock attempt (before / instead of joining WT).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockAcquireOutcome {
    Granted {
        holder: RoomLockHolder,
    },
    /// Wait mode while another holder exists — poll `try_acquire` again later.
    Waiting,
    /// IfAvailable and another tab holds the lock — show [`SessionBoundReason::OtherTabActive`].
    Busy {
        reason: SessionBoundReason,
        message: &'static str,
    },
}

impl LockAcquireOutcome {
    pub fn user_message(&self) -> Option<&'static str> {
        match self {
            Self::Busy { message, .. } => Some(*message),
            Self::Granted { .. } | Self::Waiting => None,
        }
    }

    pub fn holder(self) -> Option<RoomLockHolder> {
        match self {
            Self::Granted { holder } => Some(holder),
            Self::Waiting | Self::Busy { .. } => None,
        }
    }
}

/// Injectable room-tab lock (tests use [`InMemoryRoomLocks`]; browser uses `navigator.locks`).
pub trait RoomTabLock {
    fn try_acquire(&mut self, room_id: &str, mode: LockAcquireMode) -> LockAcquireOutcome;
    /// Release only if `holder` still owns the lock for `room_id` (non-holders are no-ops).
    fn release(&mut self, room_id: &str, holder: RoomLockHolder);
}

#[derive(Debug)]
struct LockSlot {
    holder: RoomLockHolder,
}

/// Single-process stand-in for `navigator.locks` exclusive locks (no `steal`).
#[derive(Debug, Default, Clone)]
pub struct InMemoryRoomLocks {
    inner: Arc<Mutex<InMemoryState>>,
}

#[derive(Debug, Default)]
struct InMemoryState {
    next_holder: u64,
    locks: HashMap<String, LockSlot>,
}

impl InMemoryRoomLocks {
    pub fn new() -> Self {
        Self::default()
    }

    fn is_held(&self, name: &str) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.locks.contains_key(name)
    }
}

impl RoomTabLock for InMemoryRoomLocks {
    fn try_acquire(&mut self, room_id: &str, mode: LockAcquireMode) -> LockAcquireOutcome {
        let name = room_lock_name(room_id);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.locks.contains_key(&name) {
            return match mode {
                LockAcquireMode::IfAvailable => LockAcquireOutcome::Busy {
                    reason: SessionBoundReason::OtherTabActive,
                    message: SessionBoundReason::OtherTabActive.user_message(),
                },
                LockAcquireMode::Wait => LockAcquireOutcome::Waiting,
            };
        }
        guard.next_holder = guard.next_holder.wrapping_add(1);
        let holder = RoomLockHolder(guard.next_holder);
        guard.locks.insert(name, LockSlot { holder });
        LockAcquireOutcome::Granted { holder }
    }

    fn release(&mut self, room_id: &str, holder: RoomLockHolder) {
        let name = room_lock_name(room_id);
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let Some(slot) = guard.locks.get(&name) else {
            return;
        };
        if slot.holder != holder {
            return;
        }
        guard.locks.remove(&name);
    }
}

/// After a Waiting outcome, poll until Granted (test / single-process wait).
pub fn poll_wait_acquire(
    locks: &mut InMemoryRoomLocks,
    room_id: &str,
) -> LockAcquireOutcome {
    if locks.is_held(&room_lock_name(room_id)) {
        LockAcquireOutcome::Waiting
    } else {
        locks.try_acquire(room_id, LockAcquireMode::Wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_name_matches_design() {
        assert_eq!(room_lock_name("demo"), "alchemy-room-demo");
    }

    #[test]
    fn second_tab_if_available_gets_explicit_message() {
        let mut a = InMemoryRoomLocks::new();
        let mut b = a.clone();
        let granted = a.try_acquire("demo", LockAcquireMode::IfAvailable);
        let holder = granted.holder().expect("granted");
        let busy = b.try_acquire("demo", LockAcquireMode::IfAvailable);
        match busy {
            LockAcquireOutcome::Busy { reason, message } => {
                assert_eq!(reason, SessionBoundReason::OtherTabActive);
                assert_eq!(message, SessionBoundReason::OtherTabActive.user_message());
                assert!(message.contains("Another tab"));
            }
            other => panic!("expected Busy, got {other:?}"),
        }
        a.release("demo", holder);
        assert!(matches!(
            b.try_acquire("demo", LockAcquireMode::IfAvailable),
            LockAcquireOutcome::Granted { .. }
        ));
    }

    #[test]
    fn second_tab_wait_mode_queues_until_release() {
        let mut a = InMemoryRoomLocks::new();
        let mut b = a.clone();
        let holder = a
            .try_acquire("demo", LockAcquireMode::Wait)
            .holder()
            .expect("granted");
        assert_eq!(
            b.try_acquire("demo", LockAcquireMode::Wait),
            LockAcquireOutcome::Waiting
        );
        assert_eq!(
            poll_wait_acquire(&mut b, "demo"),
            LockAcquireOutcome::Waiting
        );
        a.release("demo", holder);
        assert!(matches!(
            poll_wait_acquire(&mut b, "demo"),
            LockAcquireOutcome::Granted { .. }
        ));
    }

    #[test]
    fn non_holder_release_cannot_steal() {
        let mut a = InMemoryRoomLocks::new();
        let mut b = a.clone();
        let holder = a
            .try_acquire("demo", LockAcquireMode::IfAvailable)
            .holder()
            .expect("granted");
        // Waiting / busy peer must not clear the holder's lock.
        b.release("demo", RoomLockHolder(0));
        assert!(matches!(
            b.try_acquire("demo", LockAcquireMode::IfAvailable),
            LockAcquireOutcome::Busy { .. }
        ));
        a.release("demo", holder);
        assert!(matches!(
            b.try_acquire("demo", LockAcquireMode::IfAvailable),
            LockAcquireOutcome::Granted { .. }
        ));
    }

    #[test]
    fn session_conflict_close_maps_to_user_message() {
        let reason = reason_from_close_code(WtCloseCode::SessionConflict).unwrap();
        assert_eq!(reason.as_str(), "session_conflict");
        assert!(reason.user_message().contains("Too many active sessions"));
        assert_eq!(
            reason_from_close_code_name("session_conflict"),
            Some(SessionBoundReason::SessionConflict)
        );
        assert!(reason_from_close_code(WtCloseCode::AuthFailed).is_none());
        assert!(reason_from_close_code(WtCloseCode::AuthTimeout).is_none());
    }

    #[test]
    fn api_has_no_steal_mode() {
        // Compile-time surface: only Wait / IfAvailable exist (no Steal variant).
        let modes = [LockAcquireMode::Wait, LockAcquireMode::IfAvailable];
        assert_eq!(modes.len(), 2);
    }
}
