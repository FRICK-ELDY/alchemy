//! Chunked generational slab with lock-free reads under an epoch pin.

use core::marker::PhantomData;
use core::sync::atomic::{AtomicPtr, AtomicU32, AtomicUsize, Ordering};
use std::collections::VecDeque;
use std::sync::Mutex;

use crate::epoch::EpochDomain;
use crate::handle::next_generation;
use crate::handle::SlotHandle;
use crate::handle::GEN_MASK;

/// Occupied flag stored in slot state (bit 31).
const OCCUPIED_BIT: u32 = 1 << 31;

/// 256 slots per chunk.
const CHUNK_SHIFT: usize = 8;
const CHUNK_LEN: usize = 1 << CHUNK_SHIFT;
const CHUNK_MASK: u32 = (CHUNK_LEN as u32) - 1;
/// 65_536 slots total; insert is fail-closed beyond this bound.
const NUM_CHUNKS: usize = 256;
const MAX_SLOTS: usize = CHUNK_LEN * NUM_CHUNKS;

struct Slot<T> {
    state: AtomicU32,
    ptr: AtomicPtr<T>,
}

struct Alloc {
    next_slot: u32,
    free_queue: VecDeque<u32>,
    live: usize,
}

/// Lock-free-read slab. Chunks are heap allocated on demand and never moved
/// until [`Drop`].
pub struct ConcurrentSlab<T> {
    chunks: Box<[AtomicPtr<Slot<T>>]>,
    alloc: Mutex<Alloc>,
    live_atomic: AtomicUsize,
    epoch: EpochDomain<T>,
}

/// Reader pin. Lookups through [`Self::get`] stay valid until the pin is dropped.
pub struct EpochPin<'a, T> {
    slab: &'a ConcurrentSlab<T>,
    epoch_idx: usize,
    _nosend: PhantomData<*const T>,
}

impl<T> ConcurrentSlab<T> {
    /// Empty slab. Directory storage is allocated once and never relocated.
    #[must_use]
    pub fn new() -> Self {
        let mut dir = Vec::with_capacity(NUM_CHUNKS);
        for _ in 0..NUM_CHUNKS {
            dir.push(AtomicPtr::new(core::ptr::null_mut()));
        }
        Self {
            chunks: dir.into_boxed_slice(),
            alloc: Mutex::new(Alloc {
                next_slot: 0,
                free_queue: VecDeque::new(),
                live: 0,
            }),
            live_atomic: AtomicUsize::new(0),
            epoch: EpochDomain::new(),
        }
    }

    /// Pin the current epoch for lock-free reads.
    #[must_use]
    pub fn pin(&self) -> EpochPin<'_, T> {
        EpochPin {
            slab: self,
            epoch_idx: self.epoch.pin(),
            _nosend: PhantomData,
        }
    }

    /// Occupied slot count (relaxed).
    #[must_use]
    pub fn live_count(&self) -> usize {
        self.live_atomic.load(Ordering::Relaxed)
    }

    /// Drop retired values whose readers have left the retire epoch.
    pub fn reclaim(&self) {
        self.epoch.try_reclaim();
    }

    /// Insert `value`. Writers are serialized; readers do not wait on this lock
    /// except that they never take it.
    ///
    /// # Errors
    /// Returns `Err(value)` when the slab is full or chunk allocation fails.
    pub fn try_insert(&self, value: T) -> Result<SlotHandle, T> {
        let mut alloc = self.lock_alloc();
        if !alloc.free_queue.is_empty() {
            let boxed = Box::new(value);
            let Some(slot) = alloc.free_queue.pop_front() else {
                return Err(*boxed);
            };
            let entry = self.slot_ref(slot);
            let Some(entry) = entry else {
                alloc.free_queue.push_front(slot);
                return Err(*boxed);
            };
            let generation = entry.state.load(Ordering::Relaxed) & GEN_MASK;
            let boxed = Box::into_raw(boxed);
            let old = entry.ptr.swap(boxed, Ordering::AcqRel);
            self.retire_ptr(old);
            entry
                .state
                .store(OCCUPIED_BIT | generation, Ordering::Release);
            alloc.live += 1;
            self.live_atomic.store(alloc.live, Ordering::Relaxed);
            self.epoch.try_reclaim();
            return Ok(SlotHandle::from_raw(slot, generation));
        }
        let slot = alloc.next_slot;
        if (slot as usize) >= MAX_SLOTS {
            return Err(value);
        }
        let chunk_idx = (slot >> CHUNK_SHIFT) as usize;
        if self.ensure_chunk(chunk_idx).is_none() {
            return Err(value);
        }
        let Some(entry) = self.slot_ref(slot) else {
            return Err(value);
        };
        if alloc
            .free_queue
            .try_reserve((slot as usize).saturating_add(1))
            .is_err()
        {
            return Err(value);
        }
        let boxed = Box::into_raw(Box::new(value));
        entry.ptr.store(boxed, Ordering::Release);
        entry.state.store(OCCUPIED_BIT | 1, Ordering::Release);
        alloc.next_slot = slot + 1;
        alloc.live += 1;
        self.live_atomic.store(alloc.live, Ordering::Relaxed);
        Ok(SlotHandle::from_raw(slot, 1))
    }

    /// Replace the published value for a live handle. Generation is unchanged.
    ///
    /// # Errors
    /// Returns `Err(value)` when `handle` is stale or the slot is free.
    pub fn update(&self, handle: SlotHandle, value: T) -> Result<(), T> {
        let _alloc = self.lock_alloc();
        let Some(entry) = self.slot_ref(handle.slot) else {
            return Err(value);
        };
        let expected = OCCUPIED_BIT | (handle.generation & GEN_MASK);
        if entry.state.load(Ordering::Acquire) != expected {
            return Err(value);
        }
        let boxed = Box::into_raw(Box::new(value));
        let old = entry.ptr.swap(boxed, Ordering::AcqRel);
        self.retire_ptr(old);
        self.epoch.try_reclaim();
        Ok(())
    }

    /// Remove a live handle. Subsequent lock-free lookups of `handle` return `None`.
    pub fn remove(&self, handle: SlotHandle) -> bool {
        let mut alloc = self.lock_alloc();
        let Some(entry) = self.slot_ref(handle.slot) else {
            return false;
        };
        let expected = OCCUPIED_BIT | (handle.generation & GEN_MASK);
        if entry.state.load(Ordering::Acquire) != expected {
            return false;
        }
        let next = next_generation(handle.generation);
        entry.state.store(next, Ordering::Release);
        let old = entry.ptr.swap(core::ptr::null_mut(), Ordering::AcqRel);
        self.retire_ptr(old);
        alloc.free_queue.push_back(handle.slot);
        alloc.live -= 1;
        self.live_atomic.store(alloc.live, Ordering::Relaxed);
        self.epoch.try_reclaim();
        true
    }

    fn lock_alloc(&self) -> std::sync::MutexGuard<'_, Alloc> {
        self.alloc
            .lock()
            .expect("concurrent slab alloc lock poisoned")
    }

    fn retire_ptr(&self, ptr: *mut T) {
        if ptr.is_null() {
            return;
        }
        // SAFETY: `ptr` was produced by `Box::into_raw` and is no longer
        // published in the slot after the swap that returned it. The epoch
        // domain keeps the raw pointer until outstanding pins end; it does
        // not reconstruct `Box<T>` while shared `&T` borrows may still exist.
        unsafe {
            self.epoch.retire(ptr);
        }
    }

    fn slot_ptr(&self, slot: u32) -> *const Slot<T> {
        let chunk_idx = (slot >> CHUNK_SHIFT) as usize;
        if chunk_idx >= NUM_CHUNKS {
            return core::ptr::null();
        }
        let chunk_ptr = self.chunks[chunk_idx].load(Ordering::Acquire);
        if chunk_ptr.is_null() {
            return core::ptr::null();
        }
        // SAFETY: `ensure_chunk` publishes a `CHUNK_LEN` allocation that is
        // never moved or freed until `Drop`. `slot` is in-range for this chunk.
        unsafe { chunk_ptr.add((slot & CHUNK_MASK) as usize) }
    }

    fn slot_ref(&self, slot: u32) -> Option<&Slot<T>> {
        let ptr = self.slot_ptr(slot);
        if ptr.is_null() {
            None
        } else {
            // SAFETY: `slot_ptr` returned a live slot inside an immortal chunk.
            Some(unsafe { &*ptr })
        }
    }

    fn ensure_chunk(&self, chunk_idx: usize) -> Option<*mut Slot<T>> {
        let existing = self.chunks[chunk_idx].load(Ordering::Acquire);
        if !existing.is_null() {
            return Some(existing);
        }
        let mut slots: Vec<Slot<T>> = Vec::new();
        slots.try_reserve_exact(CHUNK_LEN).ok()?;
        for _ in 0..CHUNK_LEN {
            slots.push(Slot {
                state: AtomicU32::new(1),
                ptr: AtomicPtr::new(core::ptr::null_mut()),
            });
        }
        let raw = Box::into_raw(slots.into_boxed_slice()) as *mut Slot<T>;
        match self.chunks[chunk_idx].compare_exchange(
            core::ptr::null_mut(),
            raw,
            Ordering::Release,
            Ordering::Acquire,
        ) {
            Ok(_) => Some(raw),
            Err(winner) => {
                // SAFETY: we lost the race; `raw` was never published.
                unsafe {
                    drop(Box::from_raw(core::ptr::slice_from_raw_parts_mut(
                        raw, CHUNK_LEN,
                    )));
                }
                Some(winner)
            }
        }
    }

    fn get_pinned(&self, handle: SlotHandle) -> Option<&T> {
        let slot = self.slot_ptr(handle.slot);
        if slot.is_null() {
            return None;
        }
        // SAFETY: immortal chunk slot.
        let entry = unsafe { &*slot };
        let expected = OCCUPIED_BIT | (handle.generation & GEN_MASK);
        let state1 = entry.state.load(Ordering::Acquire);
        if state1 != expected {
            return None;
        }
        let ptr = entry.ptr.load(Ordering::Acquire);
        let state2 = entry.state.load(Ordering::Acquire);
        if ptr.is_null() || state2 != expected {
            return None;
        }
        // SAFETY: `ptr` was published by the writer and epoch pin prevents
        // reclaim from dropping it while this borrow is live. The second
        // generation check fails closed if the slot was removed after `state1`.
        Some(unsafe { &*ptr })
    }
}

impl<T> Default for ConcurrentSlab<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Drop for ConcurrentSlab<T> {
    fn drop(&mut self) {
        for dir_slot in self.chunks.iter_mut() {
            let raw = *dir_slot.get_mut();
            if raw.is_null() {
                continue;
            }
            let slice_ptr = core::ptr::slice_from_raw_parts_mut(raw, CHUNK_LEN);
            // SAFETY: chunk allocations are unique to this slab and `Drop`
            // has exclusive access.
            let boxed = unsafe { Box::from_raw(slice_ptr) };
            for entry in boxed.iter() {
                let ptr = entry.ptr.load(Ordering::Relaxed);
                if !ptr.is_null() {
                    // SAFETY: live published value; no pins remain.
                    unsafe {
                        drop(Box::from_raw(ptr));
                    }
                }
            }
        }
        self.epoch.drain_all();
    }
}

impl<'a, T> EpochPin<'a, T> {
    /// Lock-free O(1) lookup. Stale generation, free slot, or unknown index → `None`.
    ///
    /// The returned reference is bound to this pin so the value cannot be
    /// reclaimed while the borrow is live.
    #[must_use]
    pub fn get(&self, handle: SlotHandle) -> Option<&T> {
        self.slab.get_pinned(handle)
    }
}

impl<T> Drop for EpochPin<'_, T> {
    fn drop(&mut self) {
        self.slab.epoch.unpin(self.epoch_idx);
    }
}

// SAFETY: slots hold `T` behind `Box`; `T: Send` lets values move to the
// writer or drop thread. Directory pointers are atomic.
unsafe impl<T: Send> Send for ConcurrentSlab<T> {}
// SAFETY: readers only load atomics and shared `&T`; writers serialize through
// `alloc`. `T: Sync` is required because pins hand out `&T` across threads.
unsafe impl<T: Send + Sync> Sync for ConcurrentSlab<T> {}
