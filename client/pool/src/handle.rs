//! Generational slot handle shared by [`crate::SlotPool`] and [`crate::ConcurrentSlab`].

/// 24-bit generation mask. Generation `0` is reserved and never issued.
pub(crate) const GEN_MASK: u32 = 0x00ff_ffff;

/// Copyable `(slot, generation)` pair. Generation `0` is never valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlotHandle {
    pub(crate) slot: u32,
    pub(crate) generation: u32,
}

impl SlotHandle {
    /// Build a handle when `generation` is a non-zero 24-bit value.
    #[must_use]
    pub const fn new(slot: u32, generation: u32) -> Option<Self> {
        if generation == 0 || generation > GEN_MASK {
            None
        } else {
            Some(Self { slot, generation })
        }
    }

    /// Slot index.
    #[must_use]
    pub const fn slot(self) -> u32 {
        self.slot
    }

    /// Non-zero 24-bit generation.
    #[must_use]
    pub const fn generation(self) -> u32 {
        self.generation
    }

    /// Construct without validating `generation`. Callers must pass a live issued pair.
    #[inline]
    pub(crate) const fn from_raw(slot: u32, generation: u32) -> Self {
        Self { slot, generation }
    }
}

/// Advance a 24-bit generation, skipping `0` on wrap.
#[inline]
pub(crate) const fn next_generation(generation: u32) -> u32 {
    let next = generation.wrapping_add(1) & GEN_MASK;
    if next == 0 {
        1
    } else {
        next
    }
}
