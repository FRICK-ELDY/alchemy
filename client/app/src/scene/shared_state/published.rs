//! Writer-serialized `ArcSwap` publication for bulk scene snapshots (s-1094).
//!
//! Guarantees: readers [`Self::load`] without taking the writer mutex; writers serialize
//! through [`Self::write`] and publish a new `Arc` on commit/drop. Poison recovers the
//! inner value so Leave / remount cannot lose the last published snapshot.
//! Non-guarantees: in-place mutation of the published value (callers clone-on-write).

use std::sync::{Arc, Mutex, MutexGuard};

use arc_swap::ArcSwap;

/// Clone-on-write cell: one writer mutex, lock-free `Arc` loads.
pub struct PublishedArc<T> {
    writer: Mutex<()>,
    published: ArcSwap<T>,
}

/// Exclusive writer that publishes on [`Drop`].
pub struct PublishedWriteGuard<'a, T: Clone> {
    cell: &'a PublishedArc<T>,
    _guard: MutexGuard<'a, ()>,
    value: T,
    dirty: bool,
}

impl<T> PublishedArc<T> {
    /// Publish `initial` as the first snapshot.
    #[must_use]
    pub fn new(initial: T) -> Self {
        Self {
            writer: Mutex::new(()),
            published: ArcSwap::from_pointee(initial),
        }
    }

    /// Lock-free `Arc` clone of the current snapshot.
    #[must_use]
    pub fn load(&self) -> Arc<T> {
        self.published.load_full()
    }
}

impl<T: Clone> PublishedArc<T> {
    /// Replace the published snapshot. Serializes with in-flight [`Self::write`] guards.
    pub fn store(&self, value: T) {
        let _guard = self.lock_writer();
        self.published.store(Arc::new(value));
    }

    /// Clone the current snapshot for mutation. [`PublishedWriteGuard::commit`] or Drop publishes.
    pub fn write(&self) -> PublishedWriteGuard<'_, T> {
        let guard = self.lock_writer();
        PublishedWriteGuard {
            cell: self,
            _guard: guard,
            value: (*self.published.load_full()).clone(),
            dirty: true,
        }
    }

    fn lock_writer(&self) -> MutexGuard<'_, ()> {
        self.writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl<T: Clone> PublishedWriteGuard<'_, T> {
    /// Publish now while keeping the writer mutex. Callers bump dependent epochs after this.
    pub fn commit(&mut self) {
        self.publish();
    }

    /// Drop without publishing (generation mismatch / no-op).
    pub fn abort(&mut self) {
        self.dirty = false;
    }

    fn publish(&mut self) {
        if !self.dirty {
            return;
        }
        self.cell.published.store(Arc::new(self.value.clone()));
        self.dirty = false;
    }
}

impl<T: Clone> std::ops::Deref for PublishedWriteGuard<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T: Clone> std::ops::DerefMut for PublishedWriteGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}

impl<T: Clone> Drop for PublishedWriteGuard<'_, T> {
    fn drop(&mut self) {
        self.publish();
    }
}
