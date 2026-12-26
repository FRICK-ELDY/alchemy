//! Unit and stress tests for `alchemy-pool`.

use std::fmt::Debug;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use crate::{CachePadded, ConcurrentSlab, SlotHandle, SlotPool};

fn must<T>(value: Option<T>, msg: &str) -> T {
    match value {
        Some(v) => v,
        None => panic!("{msg}"),
    }
}

fn must_ok<T, E: Debug>(value: Result<T, E>, msg: &str) -> T {
    match value {
        Ok(v) => v,
        Err(err) => panic!("{msg}: {err:?}"),
    }
}

#[test]
fn cache_padded_is_128_aligned() {
    assert_eq!(core::mem::align_of::<CachePadded<u8>>(), 128);
    assert_eq!(core::mem::size_of::<CachePadded<u8>>(), 128);
    let padded = CachePadded::new(7u8);
    assert_eq!(*padded.get(), 7);
}

#[test]
fn slot_pool_fifo_reuse_order() {
    let mut pool = SlotPool::new();
    let a = must_ok(pool.insert("a"), "insert a");
    let b = must_ok(pool.insert("b"), "insert b");
    let c = must_ok(pool.insert("c"), "insert c");
    assert_eq!(pool.remove(a), Some("a"));
    assert_eq!(pool.remove(b), Some("b"));
    let reused_a = must_ok(pool.insert("a2"), "reuse a");
    let reused_b = must_ok(pool.insert("b2"), "reuse b");
    assert_eq!(reused_a.slot(), a.slot());
    assert_eq!(reused_b.slot(), b.slot());
    assert_ne!(reused_a.generation(), a.generation());
    assert_eq!(pool.get(c), Some(&"c"));
    assert_eq!(pool.get(a), None);
}

#[test]
fn slot_pool_generation_wrap_skips_zero() {
    let mut pool = SlotPool::new();
    let handle = must_ok(pool.insert(1u32), "insert");
    pool.set_generation_for_test(handle.slot(), 0x00ff_ffff);
    let live = must(SlotHandle::new(handle.slot(), 0x00ff_ffff), "max gen");
    assert_eq!(pool.get(live), Some(&1));
    assert_eq!(pool.remove(live), Some(1));
    let wrapped = must_ok(pool.insert(2u32), "reinsert");
    assert_eq!(wrapped.slot(), handle.slot());
    assert_eq!(wrapped.generation(), 1);
    assert!(SlotHandle::new(wrapped.slot(), 0).is_none());
}

#[test]
fn slot_pool_recycle_keeps_capacity() {
    let mut pool = SlotPool::new();
    let handle = must(
        pool.alloc_reused(
            || String::with_capacity(64),
            |s| {
                s.push_str("hello");
            },
        ),
        "alloc",
    );
    let cap_before = must(pool.get(handle), "live").capacity();
    assert!(cap_before >= 64);
    assert!(pool.remove_recycle(handle, |s| s.clear()));
    assert_eq!(pool.get(handle), None);
    let reused = must(
        pool.alloc_reused(String::new, |s| s.push_str("world")),
        "reuse",
    );
    let value = must(pool.get(reused), "reused live");
    assert_eq!(value.as_str(), "world");
    assert_eq!(value.capacity(), cap_before);
    assert_eq!(reused.slot(), handle.slot());
}

#[test]
fn slot_pool_get_two_mut_rejects_same_slot() {
    let mut pool = SlotPool::new();
    let a = must_ok(pool.insert(1u32), "a");
    let b = must_ok(pool.insert(2u32), "b");
    let (same_a, same_b) = pool.get_two_mut(a, a);
    assert!(same_a.is_none() && same_b.is_none());
    let (left, right) = pool.get_two_mut(a, b);
    *must(left, "left") = 10;
    *must(right, "right") = 20;
    assert_eq!(pool.get(a), Some(&10));
    assert_eq!(pool.get(b), Some(&20));
}

#[test]
fn slot_pool_try_insert_and_stale_get() {
    let mut pool = must(SlotPool::try_with_capacity(4), "reserve");
    let handle = must_ok(pool.try_insert(9u8), "insert");
    assert_eq!(pool.remove(handle), Some(9));
    assert_eq!(pool.get(handle), None);
    assert_eq!(pool.get_mut(handle), None);
    assert!(SlotPool::<u8>::try_with_capacity(usize::MAX).is_none());
}

#[test]
fn concurrent_slab_stale_generation_is_none() {
    let slab = ConcurrentSlab::new();
    let handle = must_ok(slab.try_insert(42u32), "insert");
    {
        let pin = slab.pin();
        assert_eq!(pin.get(handle), Some(&42));
    }
    let pin = slab.pin();
    let live = must(pin.get(handle), "live under pin");
    assert_eq!(*live, 42);
    assert!(slab.remove(handle));
    assert_eq!(*live, 42);
    assert_eq!(pin.get(handle), None);
    drop(pin);
    slab.reclaim();
    let pin = slab.pin();
    assert_eq!(pin.get(handle), None);
}

#[test]
fn concurrent_slab_full_insert_returns_value() {
    let slab = ConcurrentSlab::new();
    let mut last = None;
    for i in 0..65_536u32 {
        last = Some(must_ok(slab.try_insert(i), "fill slab"));
    }
    match slab.try_insert(7) {
        Ok(_) => panic!("expected MAX_SLOTS fail-closed"),
        Err(v) => assert_eq!(v, 7),
    }
    let handle = must(last, "last live handle");
    let pin = slab.pin();
    assert_eq!(pin.get(handle), Some(&65_535));
}

#[test]
fn concurrent_slab_update_keeps_generation() {
    let slab = ConcurrentSlab::new();
    let handle = must_ok(slab.try_insert(1u32), "insert");
    must_ok(slab.update(handle, 2u32), "update");
    let pin = slab.pin();
    assert_eq!(pin.get(handle), Some(&2));
}

fn pack_handle(handle: SlotHandle) -> u64 {
    (u64::from(handle.slot()) << 32) | u64::from(handle.generation())
}

fn unpack_handle(bits: u64) -> Option<SlotHandle> {
    if bits == 0 {
        return None;
    }
    SlotHandle::new((bits >> 32) as u32, bits as u32)
}

#[test]
fn concurrent_slab_stress_stale_is_fail_closed() {
    const READERS: usize = 4;
    const ITERS: usize = 8_000;
    let slab = Arc::new(ConcurrentSlab::<u32>::new());
    let published = Arc::new(AtomicU64::new(0));
    let stale = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let stale_hits = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(READERS + 1));

    let mut readers = Vec::new();
    for _ in 0..READERS {
        let slab = Arc::clone(&slab);
        let published = Arc::clone(&published);
        let stale = Arc::clone(&stale);
        let stop = Arc::clone(&stop);
        let stale_hits = Arc::clone(&stale_hits);
        let barrier = Arc::clone(&barrier);
        readers.push(thread::spawn(move || {
            barrier.wait();
            while !stop.load(Ordering::Relaxed) {
                if let Some(handle) = unpack_handle(published.load(Ordering::Acquire)) {
                    let pin = slab.pin();
                    let _ = pin.get(handle);
                }
                if let Some(handle) = unpack_handle(stale.load(Ordering::Acquire)) {
                    let pin = slab.pin();
                    if pin.get(handle).is_some() {
                        stale_hits.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }));
    }

    barrier.wait();
    for i in 0..ITERS {
        let handle = must_ok(slab.try_insert(i as u32), "stress insert");
        published.store(pack_handle(handle), Ordering::Release);
        {
            let pin = slab.pin();
            assert_eq!(pin.get(handle), Some(&(i as u32)));
        }
        must_ok(
            slab.update(handle, (i as u32).wrapping_add(1)),
            "stress update",
        );
        published.store(0, Ordering::Release);
        assert!(slab.remove(handle));
        stale.store(pack_handle(handle), Ordering::Release);
        if i % 16 == 0 {
            slab.reclaim();
        }
        let pin = slab.pin();
        if pin.get(handle).is_some() {
            stale_hits.fetch_add(1, Ordering::Relaxed);
        }
    }
    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        match reader.join() {
            Ok(()) => {}
            Err(_) => panic!("reader join"),
        }
    }
    assert_eq!(stale_hits.load(Ordering::Relaxed), 0);
}

#[test]
fn concurrent_slab_readers_observe_no_uaf_after_reclaim() {
    const READERS: usize = 3;
    let slab = Arc::new(ConcurrentSlab::<u64>::new());
    let stop = Arc::new(AtomicBool::new(false));
    let seen = Arc::new(AtomicUsize::new(0));
    let live = Arc::new(AtomicUsize::new(usize::MAX));
    let barrier = Arc::new(Barrier::new(READERS + 1));

    let handle = must_ok(slab.try_insert(0xA5A5_u64), "seed");
    live.store(handle.slot() as usize, Ordering::Release);
    let generation = handle.generation();

    let mut readers = Vec::new();
    for _ in 0..READERS {
        let slab = Arc::clone(&slab);
        let stop = Arc::clone(&stop);
        let seen = Arc::clone(&seen);
        let live = Arc::clone(&live);
        let barrier = Arc::clone(&barrier);
        readers.push(thread::spawn(move || {
            barrier.wait();
            while !stop.load(Ordering::Relaxed) {
                let slot = live.load(Ordering::Acquire);
                if slot == usize::MAX {
                    continue;
                }
                let Some(h) = SlotHandle::new(slot as u32, generation) else {
                    continue;
                };
                let pin = slab.pin();
                if let Some(value) = pin.get(h) {
                    assert_eq!(*value, 0xA5A5_u64);
                    seen.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));
    }

    barrier.wait();
    for n in 1..500 {
        must_ok(slab.update(handle, 0xA5A5_u64), "update");
        if n % 8 == 0 {
            slab.reclaim();
        }
    }
    while seen.load(Ordering::Relaxed) == 0 {
        thread::yield_now();
    }
    assert!(slab.remove(handle));
    live.store(usize::MAX, Ordering::Release);
    for _ in 0..8 {
        slab.reclaim();
    }
    {
        let pin = slab.pin();
        assert_eq!(pin.get(handle), None);
    }
    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        match reader.join() {
            Ok(()) => {}
            Err(_) => panic!("reader join"),
        }
    }
    assert!(seen.load(Ordering::Relaxed) > 0);
}
