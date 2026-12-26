//! Lock-free `WorldView` pose/holder table (`ConcurrentSlab` + `EntityId` index) (s-1094).
//!
//! # Guarantees
//! - Readers [`WorldTable::read`] pin the slab epoch **before** loading the `EntityId →
//!   SlotHandle` index so a concurrent replace cannot hide a live entity. Lookups are O(1);
//!   stale generations return `None`.
//! - Writers serialize on [`WorldTable::write`]. Pose/holder updates swap immutable slab
//!   values; the index `Arc` is republished only when membership changes.
//! - [`WorldTable::try_write`] returns `None` on a poisoned mutex so Frame apply can drop
//!   the tick. [`WorldTable::write`] recovers poison so Leave can still [`WorldTable::clear`].
//! - Leave / host-generation / remount clear retires every live handle; retired values drop
//!   only after outstanding pins end (`ConcurrentSlab` epoch reclaim).
//! - `client/app` never uses raw `unsafe`; generation checks fail closed.
//!
//! # Non-guarantees
//! - Writer-side `WorldView` mutation cost (apply still walks the writer copy).
//! - Cross-process sharing or lock-free writers.
//!
//! # Lock order
//! `WorldTable` writer → (`ConcurrentSlab` internal alloc lock). Readers take neither.
//! Do not acquire this writer while holding `owned_prediction` (Frame apply drops the
//! writer before epoch / prediction ingest).
//!
//! # Epoch reclaim
//! [`WorldTable::clear`] and write-guard drop call [`ConcurrentSlab::reclaim`]. A pin
//! issued before Leave/remount may still observe the previous generation until the pin
//! is dropped; lookups of removed ids fail closed (`None`).

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use alchemy_pool::{ConcurrentSlab, EpochPin, SlotHandle};
use arc_swap::ArcSwap;

use crate::scene::pose_uniforms::{EntityPose, WorldView};

/// Sentinel stored in [`WorldTable::last_frame_tick`] when no Frame has been applied.
const TICK_NONE: u64 = u64::MAX;

/// Combined pose + optional wire holder published as one immutable slab value.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WorldEntitySlot {
    pose: EntityPose,
    holder: Option<u32>,
}

/// Writer-owned [`WorldView`] plus the live slab handles. Handles stay off the read path.
struct WorldWriterState {
    view: WorldView,
    handles: HashMap<u32, SlotHandle>,
}

/// Cross-thread pose table. Writer copy is [`WorldView`]; readers use the slab.
pub struct WorldTable {
    writer: Mutex<WorldWriterState>,
    index: ArcSwap<HashMap<u32, SlotHandle>>,
    slab: ConcurrentSlab<WorldEntitySlot>,
    last_frame_tick: AtomicU64,
}

/// Exclusive writer. Mutations apply to the in-memory [`WorldView`]; drop publishes.
pub struct WorldWriteGuard<'a> {
    table: &'a WorldTable,
    guard: MutexGuard<'a, WorldWriterState>,
    dirty: bool,
}

/// Lock-free reader pin. Pose borrows stay valid until this pin is dropped.
pub struct WorldRead<'a> {
    index: Arc<HashMap<u32, SlotHandle>>,
    pin: EpochPin<'a, WorldEntitySlot>,
}

impl WorldTable {
    /// Empty table.
    #[must_use]
    pub fn new() -> Self {
        Self {
            writer: Mutex::new(WorldWriterState {
                view: WorldView::default(),
                handles: HashMap::new(),
            }),
            index: ArcSwap::from_pointee(HashMap::new()),
            slab: ConcurrentSlab::new(),
            last_frame_tick: AtomicU64::new(TICK_NONE),
        }
    }

    /// Pin the current epoch, then load the live `EntityId` index.
    #[must_use]
    pub fn read(&self) -> WorldRead<'_> {
        let pin = self.slab.pin();
        WorldRead {
            index: self.index.load_full(),
            pin,
        }
    }

    /// Exclusive writer. Recovers a poisoned mutex so Leave can still clear the table.
    pub fn write(&self) -> WorldWriteGuard<'_> {
        self.guard_from_lock(
            self.writer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    /// Exclusive writer. Poisoned mutex → `None` (Frame / Manifest apply fail closed).
    #[must_use]
    pub fn try_write(&self) -> Option<WorldWriteGuard<'_>> {
        self.writer
            .lock()
            .ok()
            .map(|guard| self.guard_from_lock(guard))
    }

    fn guard_from_lock<'a>(
        &'a self,
        guard: MutexGuard<'a, WorldWriterState>,
    ) -> WorldWriteGuard<'a> {
        WorldWriteGuard {
            table: self,
            guard,
            dirty: false,
        }
    }

    /// Last applied Frame tick, or `None` before the first apply / after clear.
    #[must_use]
    pub fn last_frame_tick(&self) -> Option<u64> {
        match self.last_frame_tick.load(Ordering::Acquire) {
            TICK_NONE => None,
            tick => Some(tick),
        }
    }

    /// Replace the writer copy with [`WorldView::default`] and retire every slab value.
    pub fn clear(&self) {
        let mut guard = self.write();
        *guard = WorldView::default();
    }

    fn publish(&self, state: &mut WorldWriterState) {
        let view = &state.view;
        let mut index_changed = false;
        let pin = self.slab.pin();
        for (&id, &pose) in &view.entities {
            let next = WorldEntitySlot {
                pose,
                holder: view.entity_holders.get(&id).copied(),
            };
            if let Some(&handle) = state.handles.get(&id) {
                let unchanged = pin.get(handle).is_some_and(|cur| *cur == next);
                if unchanged {
                    continue;
                }
                if self.slab.update(handle, next).is_err() {
                    match self.slab.try_insert(next) {
                        Ok(fresh) => {
                            state.handles.insert(id, fresh);
                            index_changed = true;
                        }
                        Err(_) => {
                            log::warn!("world slab rejected reinsert for entity {id}");
                            state.handles.remove(&id);
                            index_changed = true;
                        }
                    }
                }
            } else {
                match self.slab.try_insert(next) {
                    Ok(handle) => {
                        state.handles.insert(id, handle);
                        index_changed = true;
                    }
                    Err(_) => {
                        log::warn!("world slab full; dropping entity {id}");
                    }
                }
            }
        }
        drop(pin);
        let stale: Vec<u32> = state
            .handles
            .keys()
            .copied()
            .filter(|id| !view.entities.contains_key(id))
            .collect();
        for id in stale {
            if let Some(handle) = state.handles.remove(&id) {
                let _ = self.slab.remove(handle);
                index_changed = true;
            }
        }
        if index_changed {
            self.index.store(Arc::new(state.handles.clone()));
        }
        self.last_frame_tick
            .store(view.last_frame_tick.unwrap_or(TICK_NONE), Ordering::Release);
        self.slab.reclaim();
    }
}

impl Default for WorldTable {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for WorldWriteGuard<'_> {
    type Target = WorldView;

    fn deref(&self) -> &Self::Target {
        &self.guard.view
    }
}

impl DerefMut for WorldWriteGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.dirty = true;
        &mut self.guard.view
    }
}

impl WorldWriteGuard<'_> {
    /// Drop without publishing when the tick was rejected and the writer copy is unchanged.
    pub fn skip_publish(&mut self) {
        self.dirty = false;
    }
}

impl Drop for WorldWriteGuard<'_> {
    fn drop(&mut self) {
        if self.dirty {
            self.table.publish(&mut self.guard);
        }
    }
}

impl WorldRead<'_> {
    /// Wire pose for `id`. Missing id or stale generation → `None`.
    #[must_use]
    pub fn pose(&self, id: u32) -> Option<EntityPose> {
        let handle = *self.index.get(&id)?;
        self.pin.get(handle).map(|slot| slot.pose)
    }

    /// Wire `Entity.holder` for `id` when the last Frame stored one.
    #[must_use]
    pub fn holder(&self, id: u32) -> Option<u32> {
        let handle = *self.index.get(&id)?;
        self.pin.get(handle).and_then(|slot| slot.holder)
    }

    /// Visit every indexed entity whose generation still matches.
    pub fn for_each_pose(&self, mut visit: impl FnMut(u32, EntityPose)) {
        for (&id, &handle) in self.index.iter() {
            if let Some(slot) = self.pin.get(handle) {
                visit(id, slot.pose);
            }
        }
    }

    /// Snapshot of live wire poses (Grab / inventory export; no writer mutex).
    #[must_use]
    pub fn pose_map(&self) -> HashMap<u32, EntityPose> {
        let mut out = HashMap::with_capacity(self.index.len());
        self.for_each_pose(|id, pose| {
            out.insert(id, pose);
        });
        out
    }

    /// `EntityId → (slot, generation)` for tests that pin fail-closed stale handles.
    #[cfg(test)]
    #[must_use]
    pub fn handle_for(&self, id: u32) -> Option<SlotHandle> {
        self.index.get(&id).copied()
    }

    /// Lookup a previously issued handle; stale generation → `None`.
    #[cfg(test)]
    #[must_use]
    pub fn pose_for_handle(&self, handle: SlotHandle) -> Option<EntityPose> {
        self.pin.get(handle).map(|slot| slot.pose)
    }
}
