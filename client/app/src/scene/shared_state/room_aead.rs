//! Room AEAD key rotation, dual-open/seal views, grace polling, and KeyStale transitions (x007e / x00d5).
//!
//! Guarantees: strict `room_key -> pending_room_aead` lock order matching `leave_room_local`,
//! monotonic epoch commit/grace handling, and rate-limited AEAD-fail token refresh nudges.
//! Non-guarantees: Room Token HTTP fetch or Zenoh envelope encryption/decryption.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::scene::pose_uniforms::{
    clear_pending_unless_newer, commit_pending_into_live, refresh_aead_action,
    take_pending_if_grace_expired, PendingRoomAead, RefreshAeadAction, RoomAeadOpenView,
    PENDING_ROOM_AEAD_GRACE, ROOM_KEY_EPOCH_PROBE,
};

use super::state::SharedState;

impl SharedState {
    /// Current Zenoh `wire_cap` after join (x004e).
    pub fn wire_cap(&self) -> Option<Arc<str>> {
        self.wire_cap.lock().ok().and_then(|g| g.clone())
    }

    /// Current Room AEAD key after join (x0069).
    pub fn room_key(&self) -> Option<Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>> {
        self.room_key.lock().ok().and_then(|g| g.clone())
    }

    /// Current Room key epoch after join (x007e).
    pub fn room_key_epoch(&self) -> u64 {
        self.room_key_epoch.load(Ordering::SeqCst)
    }

    pub fn set_room_key_epoch(&self, epoch: u64) {
        self.room_key_epoch.store(epoch, Ordering::SeqCst);
    }

    pub fn key_stale(&self) -> bool {
        self.key_stale.load(Ordering::SeqCst)
    }

    pub fn set_key_stale(&self, stale: bool) {
        self.key_stale.store(stale, Ordering::SeqCst);
    }

    /// Token **refresh** path (x00d5): `live+1` stashes pending AEAD for dual-open;
    /// hard KeyStale when already stale, grace later fails, or epoch gap `> 1`.
    ///
    /// Includes `0 → 1`. Join/Rejoin use [`Self::commit_room_aead`] for first install.
    pub fn note_room_aead_from_refresh(
        &self,
        room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
        epoch: u64,
    ) -> bool {
        let prev = self.room_key_epoch();
        match refresh_aead_action(prev, epoch, self.key_stale()) {
            RefreshAeadAction::Commit => {
                self.commit_room_aead(room_key, epoch);
                false
            }
            RefreshAeadAction::PreparePending => {
                self.stash_pending_room_aead(room_key, epoch);
                self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
                false
            }
            RefreshAeadAction::KeyStale => {
                if !self.key_stale() {
                    self.enter_key_stale(prev, epoch);
                }
                let _ = room_key;
                self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
                true
            }
            RefreshAeadAction::IgnoreBackward => {
                log::warn!(
                    "room_key_epoch Token went backwards ({prev} → {epoch}); keeping live AEAD"
                );
                let _ = room_key;
                false
            }
            RefreshAeadAction::IgnoreWhileStale => {
                let _ = room_key;
                self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
                true
            }
        }
    }

    /// Stash next key for seamless dual-open (x00d5). Live AEAD unchanged.
    pub(super) fn stash_pending_room_aead(
        &self,
        room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
        epoch: u64,
    ) {
        let key = Arc::new(room_key);
        let Ok(mut slot) = self.pending_room_aead.lock() else {
            log::warn!("stash_pending_room_aead: mutex poisoned");
            return;
        };
        let renew = slot.as_ref().map(|p| p.epoch != epoch).unwrap_or(true);
        if renew {
            let deadline = Instant::now() + PENDING_ROOM_AEAD_GRACE;
            log::info!(
                "room_key_epoch advanced {} → {epoch} (pending AEAD; dual-open until Manifest)",
                self.room_key_epoch()
            );
            *slot = Some(PendingRoomAead {
                key,
                epoch,
                deadline,
            });
        } else if let Some(pending) = slot.as_mut() {
            // Same pending epoch — refresh key Arc + extend grace.
            pending.key = key;
            pending.deadline = Instant::now() + PENDING_ROOM_AEAD_GRACE;
        }
    }

    /// Join / Rejoin / first install / same-epoch soft-TTL sync: set live `(key, epoch)`.
    ///
    /// Clears pending only when it is not ahead of `epoch` (a delayed same-epoch `Commit`
    /// must not wipe a newer seamless stash · x00d5).
    /// `bus_generation` bumps only when the live epoch changes (not same-epoch soft-TTL).
    pub fn commit_room_aead(
        &self,
        room_key: [u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN],
        epoch: u64,
    ) {
        let Ok(mut key_guard) = self.room_key.lock() else {
            log::warn!("commit_room_aead: room_key Mutex poisoned; refusing epoch-only update");
            return;
        };
        let prev_epoch = self.room_key_epoch();
        *key_guard = Some(Arc::new(room_key));
        self.set_room_key_epoch(epoch);
        if let Ok(mut pending) = self.pending_room_aead.lock() {
            clear_pending_unless_newer(&mut pending, epoch);
        }
        drop(key_guard);
        self.set_key_stale(false);
        if prev_epoch != epoch {
            self.bump_bus_generation();
        }
        self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
    }

    /// Manifest Accept opened with pending epoch → live←pending under
    /// `room_key` → `pending` lock order (matches [`Self::leave_room_local`]; x00d5).
    ///
    /// Pending is cleared only after live is updated. Refuse if Leave already cleared
    /// live key or the room bus is down.
    pub fn try_commit_pending_room_aead(&self, opened_epoch: u64) -> bool {
        let bus_started = self.room_bus_started.load(Ordering::SeqCst);
        let Ok(mut key_guard) = self.room_key.lock() else {
            log::warn!("try_commit_pending_room_aead: room_key poisoned; pending kept");
            return false;
        };
        let Ok(mut pending_guard) = self.pending_room_aead.lock() else {
            return false;
        };
        let Some((_key, epoch)) = commit_pending_into_live(
            &mut key_guard,
            &mut pending_guard,
            opened_epoch,
            bus_started,
        ) else {
            return false;
        };
        self.set_room_key_epoch(epoch);
        drop(pending_guard);
        drop(key_guard);
        self.set_key_stale(false);
        self.bump_bus_generation();
        self.schedule_room_key_epoch_probe(ROOM_KEY_EPOCH_PROBE);
        log::info!("pending room AEAD committed epoch={epoch} (seamless; bus_generation bumped)");
        true
    }

    /// Grace deadline exceeded or hard fail → KeyStale overlay (x00d5).
    pub fn enter_key_stale(&self, prev_epoch: u64, token_epoch: u64) {
        if let Ok(mut pending) = self.pending_room_aead.lock() {
            *pending = None;
        }
        self.set_key_stale(true);
        self.bump_remount_generation();
        self.bump_bus_generation();
        log::info!("room_key_epoch {prev_epoch} → {token_epoch} (KeyStale; Rejoin required)");
    }

    /// Poll pending grace; returns true when hard KeyStale was entered this call.
    ///
    /// Deadline check and pending clear run under the **same** pending lock so a concurrent
    /// [`Self::try_commit_pending_room_aead`] cannot commit then be overwritten by KeyStale.
    pub fn poll_pending_room_aead_grace(&self) -> bool {
        if self.key_stale() {
            return false;
        }
        let Ok(mut slot) = self.pending_room_aead.lock() else {
            return false;
        };
        let prev = self.room_key_epoch();
        let Some(epoch) = take_pending_if_grace_expired(&mut slot, Instant::now()) else {
            return false;
        };
        drop(slot);
        self.set_key_stale(true);
        self.bump_remount_generation();
        self.bump_bus_generation();
        log::info!("room_key_epoch {prev} → {epoch} (KeyStale; pending grace expired)");
        true
    }

    pub fn bump_bus_generation(&self) {
        self.bus_generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn bus_generation(&self) -> u64 {
        self.bus_generation.load(Ordering::SeqCst)
    }

    /// Pending epoch while seamless switch is in flight (`None` if idle).
    pub fn pending_room_aead_epoch(&self) -> Option<u64> {
        self.pending_room_aead
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|p| p.epoch))
    }

    /// Snapshot live `(room_key, epoch)` under one `room_key` lock (x007e wire boundary).
    pub fn live_room_aead(
        &self,
    ) -> Option<(Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>, u64)> {
        let Ok(guard) = self.room_key.lock() else {
            return None;
        };
        let key = guard.as_ref()?.clone();
        // Writers of the pair hold this mutex when updating epoch (`commit_room_aead`).
        let epoch = self.room_key_epoch.load(Ordering::SeqCst);
        Some((key, epoch))
    }

    /// Dual-open view: pending as current (if any), live as prev (x00d5).
    /// Returns `(current_key, current_epoch, prev, bus_generation)`.
    pub fn room_aead_open_view(&self) -> Option<RoomAeadOpenView> {
        let gen = self.bus_generation();
        let live = self.live_room_aead()?;
        let Ok(pending_guard) = self.pending_room_aead.lock() else {
            return Some((live.0, live.1, None, gen));
        };
        if let Some(pending) = pending_guard.as_ref() {
            let current_key = Arc::clone(&pending.key);
            let current_epoch = pending.epoch;
            let prev = Some(live);
            Some((current_key, current_epoch, prev, gen))
        } else {
            Some((live.0, live.1, None, gen))
        }
    }

    /// Seal key: pending if set, else live (x00d5). Returns `(key, epoch, bus_generation)`.
    pub fn room_aead_seal_view(
        &self,
    ) -> Option<(
        Arc<[u8; alchemy_protocol::wire_aead::ROOM_KEY_LEN]>,
        u64,
        u64,
    )> {
        let gen = self.bus_generation();
        let Ok(pending_guard) = self.pending_room_aead.lock() else {
            let (key, epoch) = self.live_room_aead()?;
            return Some((key, epoch, gen));
        };
        if let Some(pending) = pending_guard.as_ref() {
            Some((Arc::clone(&pending.key), pending.epoch, gen))
        } else {
            drop(pending_guard);
            let (key, epoch) = self.live_room_aead()?;
            Some((key, epoch, gen))
        }
    }

    /// Schedule the next guest epoch probe (Token re-fetch while joined).
    pub fn schedule_room_key_epoch_probe(&self, after: Duration) {
        if let Ok(mut slot) = self.room_key_epoch_probe_at.lock() {
            *slot = Some(Instant::now() + after);
        }
    }

    pub fn room_key_epoch_probe_due(&self, now: Instant) -> bool {
        self.room_key_epoch_probe_at
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some_and(|t| now >= t)
    }

    /// AEAD open failed while joined — nudge Token refresh so KeyStale can fire before FRAME_STALL.
    ///
    /// Not epoch-tagged: corrupt / kind-mismatch envelopes also refresh at most every 2s.
    /// Acceptable world load under rare wire errors; steady abuse still hits KeyStale or Leave.
    pub fn nudge_room_token_refresh_after_aead_fail(&self) {
        if self.key_stale() || !self.auth.lock().ok().is_some_and(|g| g.is_joined()) {
            return;
        }
        let Ok(mut slot) = self.aead_key_refresh_nudge_at.lock() else {
            return;
        };
        let now = Instant::now();
        if slot.is_some_and(|t| now.duration_since(t) < Duration::from_secs(2)) {
            return;
        }
        *slot = Some(now);
        drop(slot);
        self.force_room_token_refresh_soon();
    }
}
