//! Single-threaded generational slot pool with FIFO reuse.

use std::collections::VecDeque;

use crate::handle::{next_generation, SlotHandle};

/// Hard cap so slot indices stay inside a 32-bit handle.
const MAX_SLOT_POOL_CAP: usize = 1 << 22;

#[derive(Debug)]
struct SlotEntry<T> {
    generation: u32,
    occupied: bool,
    value: Option<T>,
}

/// Growable generational pool. Freed slots recycle through a FIFO queue so a
/// 24-bit generation wrap is delayed by the live free-list length.
#[derive(Debug)]
pub struct SlotPool<T> {
    entries: Vec<SlotEntry<T>>,
    free_queue: VecDeque<u32>,
    live: usize,
}

impl<T> Default for SlotPool<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SlotPool<T> {
    /// Empty pool. Backing storage grows on first insert.
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            free_queue: VecDeque::new(),
            live: 0,
        }
    }

    /// Reserve capacity for `cap` slots. Returns `None` on allocation failure
    /// or when `cap` exceeds the internal 4M-slot cap.
    pub fn try_with_capacity(cap: usize) -> Option<Self> {
        if cap > MAX_SLOT_POOL_CAP {
            return None;
        }
        let mut entries = Vec::new();
        let mut free_queue = VecDeque::new();
        entries.try_reserve(cap).ok()?;
        free_queue.try_reserve(cap).ok()?;
        Some(Self {
            entries,
            free_queue,
            live: 0,
        })
    }

    /// Number of currently occupied slots.
    #[must_use]
    pub fn live_count(&self) -> usize {
        self.live
    }

    /// Number of slots that have been allocated (live + free). Backing `Vec`
    /// capacity may be larger and is retained across recycle.
    #[must_use]
    pub fn allocated_slots(&self) -> usize {
        self.entries.len()
    }

    /// Insert `value`, returning the previous occupant on failure.
    ///
    /// # Errors
    /// Returns `Err(value)` when the pool is at the internal 4M-slot cap or a
    /// backing `try_reserve` fails (fail-closed OOM).
    pub fn try_insert(&mut self, value: T) -> Result<SlotHandle, T> {
        if let Some(slot) = self.free_queue.pop_front() {
            let entry = &mut self.entries[slot as usize];
            debug_assert!(!entry.occupied);
            entry.value = Some(value);
            entry.occupied = true;
            self.live += 1;
            return Ok(SlotHandle::from_raw(slot, entry.generation));
        }
        if self.entries.len() >= MAX_SLOT_POOL_CAP {
            return Err(value);
        }
        if self.entries.try_reserve(1).is_err()
            || self
                .free_queue
                .try_reserve(self.entries.capacity().max(1))
                .is_err()
        {
            return Err(value);
        }
        let slot = self.entries.len() as u32;
        self.entries.push(SlotEntry {
            generation: 1,
            occupied: true,
            value: Some(value),
        });
        self.live += 1;
        Ok(SlotHandle::from_raw(slot, 1))
    }

    /// Insert `value`, returning the occupant when the pool cannot accept it.
    ///
    /// # Errors
    /// Same fail-closed conditions as [`Self::try_insert`].
    pub fn insert(&mut self, value: T) -> Result<SlotHandle, T> {
        self.try_insert(value)
    }

    /// Reuse a recycled initialized value in place when the free queue is non-empty.
    ///
    /// `default_fn` runs only when the recycled slot has no retained value.
    /// Returns `None` on capacity exhaustion or OOM.
    pub fn alloc_reused<D, I>(&mut self, default_fn: D, init: I) -> Option<SlotHandle>
    where
        D: FnOnce() -> T,
        I: FnOnce(&mut T),
    {
        if let Some(slot) = self.free_queue.pop_front() {
            struct AllocGuard<'a> {
                queue: &'a mut VecDeque<u32>,
                slot: u32,
                armed: bool,
            }
            impl Drop for AllocGuard<'_> {
                fn drop(&mut self) {
                    if self.armed {
                        self.queue.push_front(self.slot);
                    }
                }
            }
            let generation = self.entries[slot as usize].generation;
            let mut guard = AllocGuard {
                queue: &mut self.free_queue,
                slot,
                armed: true,
            };
            {
                let entry = &mut self.entries[slot as usize];
                debug_assert!(!entry.occupied);
                if entry.value.is_none() {
                    entry.value = Some(default_fn());
                }
                if let Some(value) = entry.value.as_mut() {
                    init(value);
                }
                entry.occupied = true;
            }
            self.live += 1;
            guard.armed = false;
            return Some(SlotHandle::from_raw(slot, generation));
        }
        if self.entries.len() >= MAX_SLOT_POOL_CAP {
            return None;
        }
        if self.entries.try_reserve(1).is_err()
            || self
                .free_queue
                .try_reserve(self.entries.capacity().max(1))
                .is_err()
        {
            return None;
        }
        let slot = self.entries.len() as u32;
        let mut value = default_fn();
        init(&mut value);
        self.entries.push(SlotEntry {
            generation: 1,
            occupied: true,
            value: Some(value),
        });
        self.live += 1;
        Some(SlotHandle::from_raw(slot, 1))
    }

    /// Shared lookup. Stale generation, free slot, or unknown index → `None`.
    #[must_use]
    pub fn get(&self, handle: SlotHandle) -> Option<&T> {
        let entry = self.entries.get(handle.slot as usize)?;
        if entry.occupied && entry.generation == handle.generation {
            entry.value.as_ref()
        } else {
            None
        }
    }

    /// Exclusive lookup. Same fail-closed rules as [`Self::get`].
    pub fn get_mut(&mut self, handle: SlotHandle) -> Option<&mut T> {
        let entry = self.entries.get_mut(handle.slot as usize)?;
        if entry.occupied && entry.generation == handle.generation {
            entry.value.as_mut()
        } else {
            None
        }
    }

    /// Borrow two distinct live slots. Same slot index → `(None, None)`.
    pub fn get_two_mut(
        &mut self,
        a: SlotHandle,
        b: SlotHandle,
    ) -> (Option<&mut T>, Option<&mut T>) {
        let ia = a.slot as usize;
        let ib = b.slot as usize;
        if ia == ib || ia >= self.entries.len() || ib >= self.entries.len() {
            return (None, None);
        }
        let (ea, eb) = if ia < ib {
            let (left, right) = self.entries.split_at_mut(ib);
            (&mut left[ia], &mut right[0])
        } else {
            let (left, right) = self.entries.split_at_mut(ia);
            (&mut right[0], &mut left[ib])
        };
        let ra = if ea.occupied && ea.generation == a.generation {
            ea.value.as_mut()
        } else {
            None
        };
        let rb = if eb.occupied && eb.generation == b.generation {
            eb.value.as_mut()
        } else {
            None
        };
        (ra, rb)
    }

    /// Remove a live value and drop the slot's retained storage.
    pub fn remove(&mut self, handle: SlotHandle) -> Option<T> {
        let entry = self.entries.get_mut(handle.slot as usize)?;
        if !entry.occupied || entry.generation != handle.generation {
            return None;
        }
        entry.occupied = false;
        entry.generation = next_generation(entry.generation);
        let value = entry.value.take();
        self.live -= 1;
        self.enqueue_free(handle.slot);
        value
    }

    /// Recycle a live slot, keeping the value initialized after `reset`.
    ///
    /// Generation is bumped immediately so stale handles fail closed. The slot
    /// is returned to the FIFO even if `reset` panics.
    pub fn remove_recycle<R>(&mut self, handle: SlotHandle, reset: R) -> bool
    where
        R: FnOnce(&mut T),
    {
        let Some(entry) = self.entries.get_mut(handle.slot as usize) else {
            return false;
        };
        if !entry.occupied || entry.generation != handle.generation {
            return false;
        }
        entry.occupied = false;
        entry.generation = next_generation(entry.generation);
        self.live -= 1;
        struct RecycleGuard<'a> {
            queue: &'a mut VecDeque<u32>,
            slot: u32,
        }
        impl Drop for RecycleGuard<'_> {
            fn drop(&mut self) {
                self.queue.push_back(self.slot);
            }
        }
        let _guard = RecycleGuard {
            queue: &mut self.free_queue,
            slot: handle.slot,
        };
        if let Some(value) = entry.value.as_mut() {
            reset(value);
        }
        true
    }

    fn enqueue_free(&mut self, slot: u32) {
        self.free_queue.push_back(slot);
    }

    /// Test-only: overwrite a slot generation to exercise 24-bit wrap.
    #[cfg(test)]
    pub(crate) fn set_generation_for_test(&mut self, slot: u32, generation: u32) {
        if let Some(entry) = self.entries.get_mut(slot as usize) {
            entry.generation = generation & crate::handle::GEN_MASK;
            if entry.generation == 0 {
                entry.generation = 1;
            }
        }
    }
}
