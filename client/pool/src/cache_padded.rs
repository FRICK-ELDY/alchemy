//! 128-byte aligned wrapper used to isolate contended atomics.

use core::fmt;
use core::ops::{Deref, DerefMut};

/// Alignment covering the x86-64 L2 spatial-prefetcher pair and ARM64 / Apple
/// Silicon 128-byte cache lines.
pub const CACHE_LINE_ALIGN: usize = 128;

/// Cache-line padded wrapper (`repr(align(128))`).
#[repr(align(128))]
pub struct CachePadded<T> {
    value: T,
}

const _: () = {
    assert!(core::mem::align_of::<CachePadded<()>>() == CACHE_LINE_ALIGN);
    assert!(core::mem::align_of::<CachePadded<u8>>() == CACHE_LINE_ALIGN);
    assert!(core::mem::size_of::<CachePadded<u8>>() == CACHE_LINE_ALIGN);
};

impl<T> CachePadded<T> {
    /// Wrap `value` at 128-byte alignment.
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self { value }
    }

    /// Shared reference to the inner value.
    #[must_use]
    pub const fn get(&self) -> &T {
        &self.value
    }

    /// Exclusive reference to the inner value.
    #[must_use]
    pub fn get_mut(&mut self) -> &mut T {
        &mut self.value
    }

    /// Unwrap the inner value.
    #[must_use]
    pub fn into_inner(self) -> T {
        self.value
    }
}

impl<T> Deref for CachePadded<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl<T> DerefMut for CachePadded<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}

impl<T: Default> Default for CachePadded<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: Clone> Clone for CachePadded<T> {
    fn clone(&self) -> Self {
        Self::new(self.value.clone())
    }
}

impl<T: fmt::Debug> fmt::Debug for CachePadded<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CachePadded").field(&self.value).finish()
    }
}
