//! Preallocated single-producer / single-consumer `f32` ring for audio callbacks.
//!
//! # Guarantees
//! - All storage is allocated in [`spsc_ring`]; `push_slice` / `pop_slice` never allocate, lock,
//!   block or syscall, so they are safe inside a real-time audio callback.
//! - Exactly one [`RingProducer`] and one [`RingConsumer`] exist (neither is `Clone`); the
//!   type system, not a lock, enforces the SPSC contract. Safe Rust only (`AtomicU32` slots
//!   carry the `f32` bit pattern).
//! - Overflow never overwrites unread data and never blocks: the producer drops the excess and
//!   counts it ([`RingStats::dropped_samples`]). Underflow returns fewer samples than requested
//!   and the shortfall is counted by the consumer helper that asks for it.
//! - Capacity is rounded up to a power of two (so counters wrap correctly) and bounded by
//!   [`MAX_RING_SAMPLES`].
//!
//! # Non-guarantees
//! - Ordering across *two* rings, or relating ring fill to wall-clock time (callers convert).
//! - Preventing a consumer from reading stale data after a long stall: it simply reads what is
//!   queued; use [`RingConsumer::discard_all`] to drop a backlog (e.g. after a device switch).

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

/// Upper bound on ring capacity (≈ 64 MiB of `f32`); a sanity limit, not a target.
pub const MAX_RING_SAMPLES: usize = 1 << 24;

#[derive(Debug)]
struct Shared {
    slots: Box<[AtomicU32]>,
    mask: usize,
    /// Total samples ever written (wrapping).
    head: AtomicUsize,
    /// Total samples ever read (wrapping).
    tail: AtomicUsize,
    dropped: AtomicU64,
    underrun: AtomicU64,
}

impl Shared {
    #[inline]
    fn len(&self) -> usize {
        self.head
            .load(Ordering::Acquire)
            .wrapping_sub(self.tail.load(Ordering::Acquire))
    }
}

/// Counters shared by both ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RingStats {
    /// Samples the producer had to drop because the ring was full.
    pub dropped_samples: u64,
    /// Samples the consumer asked for with [`RingConsumer::pop_slice_or_silence`] but found missing.
    pub underrun_samples: u64,
}

/// Write end.
#[derive(Debug)]
pub struct RingProducer {
    shared: Arc<Shared>,
}

/// Read end.
#[derive(Debug)]
pub struct RingConsumer {
    shared: Arc<Shared>,
}

/// Create a ring holding at least `min_capacity` samples (rounded up to a power of two,
/// clamped to `1..=`[`MAX_RING_SAMPLES`]).
pub fn spsc_ring(min_capacity: usize) -> (RingProducer, RingConsumer) {
    let cap = min_capacity
        .clamp(1, MAX_RING_SAMPLES)
        .next_power_of_two()
        .min(MAX_RING_SAMPLES);
    let slots: Box<[AtomicU32]> = (0..cap).map(|_| AtomicU32::new(0)).collect();
    let shared = Arc::new(Shared {
        slots,
        mask: cap - 1,
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
        dropped: AtomicU64::new(0),
        underrun: AtomicU64::new(0),
    });
    (
        RingProducer {
            shared: Arc::clone(&shared),
        },
        RingConsumer { shared },
    )
}

impl RingProducer {
    /// Total capacity in samples.
    pub fn capacity(&self) -> usize {
        self.shared.mask + 1
    }

    /// Samples currently queued.
    pub fn len(&self) -> usize {
        self.shared.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Free space in samples.
    pub fn free(&self) -> usize {
        self.capacity() - self.len()
    }

    pub fn stats(&self) -> RingStats {
        stats(&self.shared)
    }

    /// Write as many samples as fit; the rest are dropped and counted. Returns samples written.
    pub fn push_slice(&mut self, src: &[f32]) -> usize {
        let s = &*self.shared;
        let head = s.head.load(Ordering::Relaxed);
        let tail = s.tail.load(Ordering::Acquire);
        let free = (s.mask + 1) - head.wrapping_sub(tail);
        let n = src.len().min(free);
        for (i, v) in src[..n].iter().enumerate() {
            s.slots[head.wrapping_add(i) & s.mask].store(v.to_bits(), Ordering::Relaxed);
        }
        s.head.store(head.wrapping_add(n), Ordering::Release);
        if n < src.len() {
            s.dropped
                .fetch_add((src.len() - n) as u64, Ordering::Relaxed);
        }
        n
    }

    /// Overwrite every queued-but-unread sample with silence, keeping the queue length (so the
    /// consumer's timing is untouched). Used to retract audio the producer already handed over
    /// but must no longer be heard (mute / block / generation change).
    ///
    /// Only the producer writes slots, so the queued region is stable apart from the consumer
    /// advancing `tail`; a sample the consumer already took stays taken (no way to retract it).
    /// Returns the number of samples that were still queued.
    pub fn silence_queued(&mut self) -> usize {
        let s = &*self.shared;
        let head = s.head.load(Ordering::Relaxed);
        let tail = s.tail.load(Ordering::Acquire);
        let queued = head.wrapping_sub(tail);
        for i in 0..queued {
            s.slots[tail.wrapping_add(i) & s.mask].store(0, Ordering::Relaxed);
        }
        // Publish the zeroes to the consumer even when no push_slice follows (weak memory models).
        s.head.store(head, Ordering::Release);
        queued
    }

    /// Write all of `src` or nothing (keeps multi-sample units such as stereo frames whole).
    /// Returns `false` (and counts the drop) when it does not fit.
    pub fn try_push_all(&mut self, src: &[f32]) -> bool {
        if src.len() > self.free() {
            self.shared
                .dropped
                .fetch_add(src.len() as u64, Ordering::Relaxed);
            return false;
        }
        self.push_slice(src);
        true
    }
}

impl RingConsumer {
    pub fn capacity(&self) -> usize {
        self.shared.mask + 1
    }

    /// Samples currently queued.
    pub fn len(&self) -> usize {
        self.shared.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn stats(&self) -> RingStats {
        stats(&self.shared)
    }

    /// Read up to `dst.len()` samples. Returns samples read.
    pub fn pop_slice(&mut self, dst: &mut [f32]) -> usize {
        let s = &*self.shared;
        let tail = s.tail.load(Ordering::Relaxed);
        let head = s.head.load(Ordering::Acquire);
        let n = dst.len().min(head.wrapping_sub(tail));
        for (i, d) in dst[..n].iter_mut().enumerate() {
            *d = f32::from_bits(s.slots[tail.wrapping_add(i) & s.mask].load(Ordering::Relaxed));
        }
        s.tail.store(tail.wrapping_add(n), Ordering::Release);
        n
    }

    /// Read exactly `dst.len()` samples or nothing. Returns `false` when not enough are queued.
    pub fn pop_exact(&mut self, dst: &mut [f32]) -> bool {
        if self.len() < dst.len() {
            return false;
        }
        self.pop_slice(dst);
        true
    }

    /// Fill `dst`, padding the missing tail with silence and counting it as underrun.
    /// Returns samples that were real.
    pub fn pop_slice_or_silence(&mut self, dst: &mut [f32]) -> usize {
        let n = self.pop_slice(dst);
        if n < dst.len() {
            dst[n..].fill(0.0);
            self.shared
                .underrun
                .fetch_add((dst.len() - n) as u64, Ordering::Relaxed);
        }
        n
    }

    /// Drop up to `n` of the oldest queued samples. Returns samples discarded.
    pub fn discard(&mut self, n: usize) -> usize {
        let s = &*self.shared;
        let tail = s.tail.load(Ordering::Relaxed);
        let head = s.head.load(Ordering::Acquire);
        let n = n.min(head.wrapping_sub(tail));
        s.tail.store(tail.wrapping_add(n), Ordering::Release);
        n
    }

    /// Drop everything queued. Returns samples discarded.
    pub fn discard_all(&mut self) -> usize {
        let s = &*self.shared;
        let head = s.head.load(Ordering::Acquire);
        let tail = s.tail.load(Ordering::Relaxed);
        s.tail.store(head, Ordering::Release);
        head.wrapping_sub(tail)
    }
}

fn stats(s: &Shared) -> RingStats {
    RingStats {
        dropped_samples: s.dropped.load(Ordering::Relaxed),
        underrun_samples: s.underrun.load(Ordering::Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_rounds_to_power_of_two() {
        let (p, c) = spsc_ring(1000);
        assert_eq!(p.capacity(), 1024);
        assert_eq!(c.capacity(), 1024);
        assert_eq!(spsc_ring(0).0.capacity(), 1);
    }

    #[test]
    fn round_trips_in_order_across_wraparound() {
        let (mut p, mut c) = spsc_ring(8);
        let mut next = 0.0f32;
        let mut expect = 0.0f32;
        for _ in 0..100 {
            let chunk: Vec<f32> = (0..5)
                .map(|_| {
                    next += 1.0;
                    next
                })
                .collect();
            assert_eq!(p.push_slice(&chunk), 5);
            let mut out = [0.0; 5];
            assert!(c.pop_exact(&mut out));
            for v in out {
                expect += 1.0;
                assert_eq!(v, expect);
            }
        }
    }

    #[test]
    fn overflow_drops_excess_and_keeps_unread_data() {
        let (mut p, mut c) = spsc_ring(4);
        assert_eq!(p.push_slice(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), 4);
        assert_eq!(p.stats().dropped_samples, 2);
        let mut out = [0.0; 4];
        assert_eq!(c.pop_slice(&mut out), 4);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn try_push_all_is_all_or_nothing() {
        let (mut p, c) = spsc_ring(4);
        assert!(p.try_push_all(&[1.0, 2.0, 3.0]));
        assert!(!p.try_push_all(&[4.0, 5.0]));
        assert_eq!(c.len(), 3);
        assert_eq!(p.stats().dropped_samples, 2);
    }

    #[test]
    fn underrun_is_padded_with_silence_and_counted() {
        let (mut p, mut c) = spsc_ring(8);
        p.push_slice(&[1.0, 2.0]);
        let mut out = [9.0; 4];
        assert_eq!(c.pop_slice_or_silence(&mut out), 2);
        assert_eq!(out, [1.0, 2.0, 0.0, 0.0]);
        assert_eq!(c.stats().underrun_samples, 2);
        assert!(!c.pop_exact(&mut [0.0; 1]));
    }

    #[test]
    fn silence_queued_zeroes_unread_samples_and_keeps_the_length() {
        let (mut p, mut c) = spsc_ring(8);
        p.push_slice(&[1.0, 2.0, 3.0, 4.0]);
        let mut one = [0.0; 1];
        assert_eq!(c.pop_slice(&mut one), 1);
        assert_eq!(p.silence_queued(), 3);
        assert_eq!(p.len(), 3);
        let mut rest = [9.0; 3];
        assert_eq!(c.pop_slice(&mut rest), 3);
        assert_eq!(rest, [0.0; 3]);
        // Later samples are not affected.
        p.push_slice(&[5.0]);
        let mut next = [0.0; 1];
        c.pop_slice(&mut next);
        assert_eq!(next, [5.0]);
    }

    #[test]
    fn discard_all_empties_the_ring() {
        let (mut p, mut c) = spsc_ring(8);
        p.push_slice(&[1.0; 6]);
        assert_eq!(c.discard_all(), 6);
        assert!(c.is_empty());
        assert_eq!(p.free(), 8);
    }

    #[test]
    fn preserves_nan_bit_patterns_and_special_values() {
        let (mut p, mut c) = spsc_ring(4);
        p.push_slice(&[f32::NAN, f32::INFINITY, -0.0]);
        let mut out = [0.0; 3];
        c.pop_slice(&mut out);
        assert!(out[0].is_nan());
        assert!(out[1].is_infinite());
        assert!(out[2].is_sign_negative());
    }

    #[test]
    fn threads_hand_off_without_loss_or_reorder() {
        let (mut p, mut c) = spsc_ring(64);
        let total = 20_000usize;
        let producer = std::thread::spawn(move || {
            let mut i = 0usize;
            while i < total {
                let end = (i + 7).min(total);
                let chunk: Vec<f32> = (i..end).map(|v| v as f32).collect();
                let n = p.push_slice(&chunk);
                // The test must not drop samples: retry the unsent tail.
                p.shared
                    .dropped
                    .fetch_sub((chunk.len() - n) as u64, Ordering::Relaxed);
                i += n;
                if n == 0 {
                    std::thread::yield_now();
                }
            }
        });
        let mut got = 0usize;
        let mut buf = [0.0f32; 13];
        while got < total {
            let n = c.pop_slice(&mut buf);
            for v in &buf[..n] {
                assert_eq!(*v, got as f32);
                got += 1;
            }
            if n == 0 {
                std::thread::yield_now();
            }
        }
        producer.join().unwrap();
    }
}
