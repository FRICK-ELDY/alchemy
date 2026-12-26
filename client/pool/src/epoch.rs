//! Three-epoch reader pins and deferred drop of retired slab values.

use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

use crate::cache_padded::CachePadded;

const EPOCH_SLOTS: usize = 3;

/// Retired heap values tagged with the global epoch at retire time.
///
/// Pointers stay raw until reclaim so outstanding [`crate::EpochPin`] borrows
/// never alias a reconstructed `Box<T>`.
pub(crate) struct EpochDomain<T> {
    global: CachePadded<AtomicU64>,
    readers: [CachePadded<AtomicUsize>; EPOCH_SLOTS],
    retired: Mutex<[Vec<*mut T>; EPOCH_SLOTS]>,
}

impl<T> EpochDomain<T> {
    pub(crate) fn new() -> Self {
        Self {
            global: CachePadded::new(AtomicU64::new(0)),
            readers: [
                CachePadded::new(AtomicUsize::new(0)),
                CachePadded::new(AtomicUsize::new(0)),
                CachePadded::new(AtomicUsize::new(0)),
            ],
            retired: Mutex::new([Vec::new(), Vec::new(), Vec::new()]),
        }
    }

    /// Pin the current epoch. The returned index must be passed to [`Self::unpin`].
    pub(crate) fn pin(&self) -> usize {
        loop {
            let epoch = self.global.load(Ordering::SeqCst);
            let idx = (epoch as usize) % EPOCH_SLOTS;
            self.readers[idx].fetch_add(1, Ordering::SeqCst);
            if self.global.load(Ordering::SeqCst) == epoch {
                return idx;
            }
            self.readers[idx].fetch_sub(1, Ordering::SeqCst);
        }
    }

    pub(crate) fn unpin(&self, idx: usize) {
        self.readers[idx].fetch_sub(1, Ordering::SeqCst);
    }

    /// Queue `ptr` for drop after readers that could observe it have unpinned.
    ///
    /// # Safety
    /// `ptr` must come from `Box::into_raw`. After this call the allocation may
    /// still be read through an [`crate::EpochPin`] issued before reclaim, but
    /// must not be written or uniquely owned until reclaim reconstructs the box.
    pub(crate) unsafe fn retire(&self, ptr: *mut T) {
        if ptr.is_null() {
            return;
        }
        let epoch = self.global.load(Ordering::SeqCst);
        let idx = (epoch as usize) % EPOCH_SLOTS;
        let mut retired = self.retired.lock().expect("epoch retired lock poisoned");
        retired[idx].push(ptr);
    }

    /// Advance the global epoch when the previous slot has no readers, then drop
    /// values that are at least two epochs old.
    pub(crate) fn try_reclaim(&self) {
        let mut retired = self.retired.lock().expect("epoch retired lock poisoned");
        for _ in 0..2 {
            let epoch = self.global.load(Ordering::SeqCst);
            let prev = ((epoch as usize) + EPOCH_SLOTS - 1) % EPOCH_SLOTS;
            if self.readers[prev].load(Ordering::SeqCst) != 0 {
                break;
            }
            self.global.store(epoch.wrapping_add(1), Ordering::SeqCst);
        }
        let epoch = self.global.load(Ordering::SeqCst);
        let current = (epoch as usize) % EPOCH_SLOTS;
        let previous = (current + EPOCH_SLOTS - 1) % EPOCH_SLOTS;
        let mut batches: [Vec<*mut T>; EPOCH_SLOTS] = [Vec::new(), Vec::new(), Vec::new()];
        for idx in 0..EPOCH_SLOTS {
            if idx == current || idx == previous {
                continue;
            }
            if self.readers[idx].load(Ordering::SeqCst) != 0 {
                continue;
            }
            batches[idx] = core::mem::take(&mut retired[idx]);
        }
        drop(retired);
        for batch in batches {
            for ptr in batch {
                // SAFETY: reclaim runs only after the retire epoch is neither
                // current nor previous and that epoch's reader count is zero,
                // so no `EpochPin` still aliases `ptr`. Reconstructing `Box<T>`
                // restores unique ownership for drop.
                unsafe {
                    drop(Box::from_raw(ptr));
                }
            }
        }
    }

    /// Drop every retired allocation. Caller must guarantee no live pins.
    pub(crate) fn drain_all(&mut self) {
        let retired = self
            .retired
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for bucket in retired.iter_mut() {
            for ptr in bucket.drain(..) {
                // SAFETY: `drain_all` runs from `ConcurrentSlab::drop`, which
                // requires exclusive ownership, so no pin can still alias `ptr`.
                unsafe {
                    drop(Box::from_raw(ptr));
                }
            }
        }
    }
}

impl<T> Drop for EpochDomain<T> {
    fn drop(&mut self) {
        self.drain_all();
    }
}

// SAFETY: retired pointers are owned exclusively by the domain; `T: Send` lets
// the allocation move to the dropping thread.
unsafe impl<T: Send> Send for EpochDomain<T> {}
// SAFETY: pin/unpin/retire/reclaim synchronize through atomics and the retired
// mutex; `T: Send` is required because reclaim drops `T` on the caller thread.
unsafe impl<T: Send> Sync for EpochDomain<T> {}
