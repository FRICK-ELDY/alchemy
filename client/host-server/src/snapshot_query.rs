//! `…/snapshot` queryable helpers (P1-1 / W4).
//!
//! Guarantees:
//! - At most one [`SceneSnapshot`] proto is retained, keyed by `scene_rev` tip.
//! - Cache miss rebuilds from a short-held COW [`SceneStore`] clone **outside**
//!   the `live_edit` Mutex (S17 structural sharing); tip / `op_chain_hash` /
//!   `duplicate_origins` are sampled under the same brief lock.
//! - Per-`session_pub` + anonymous soft token buckets shed snapshot storms
//!   **before** any ledger lock / rebuild.
//!
//! Non-guarantees: Ed25519 proof that `session_pub` owns the query (soft identity
//! for fairness only); fully sealed RenderFrame pose freshness across cache hits
//! (poses still merge from the 30Hz `snapshot` Mutex each reply); fairness under
//! rotating forged pubs (anonymous + per-pub caps still bound host CPU).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alchemy_protocol::SceneSnapshot;
use alchemy_shared_sim::{RoomSnapshot, SceneStore};

use crate::live_edit::{LiveEditLedger, SharedLiveEdit};

/// Per-`session_pub` snapshot query budget (Interest / gap storms).
pub const SNAPSHOT_PUB_CAPACITY: f64 = 4.0;
pub const SNAPSHOT_PUB_REFILL_PER_SEC: f64 = 2.0;

/// Soft host-wide budget for anonymous / missing-payload queries (cold join, probes).
pub const SNAPSHOT_ANON_CAPACITY: f64 = 8.0;
pub const SNAPSHOT_ANON_REFILL_PER_SEC: f64 = 4.0;

/// Cap distinct per-pub rows (memory bound under key rotate).
pub const MAX_SNAPSHOT_PUBS: usize = 256;

/// Idle pub rows may be GC'd when inserting at [`MAX_SNAPSHOT_PUBS`].
pub const SNAPSHOT_PUB_IDLE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone)]
struct TokenBucket {
    tokens: f64,
    capacity: f64,
    refill_per_sec: f64,
    last: Instant,
}

impl TokenBucket {
    fn new(capacity: f64, refill_per_sec: f64, now: Instant) -> Self {
        Self {
            tokens: capacity,
            capacity,
            refill_per_sec,
            last: now,
        }
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        if elapsed > 0.0 {
            self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity);
            self.last = now;
        }
    }

    fn try_take(&mut self, now: Instant) -> bool {
        self.refill(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    fn refund_one(&mut self, now: Instant) {
        self.refill(now);
        self.tokens = (self.tokens + 1.0).min(self.capacity);
    }
}

#[derive(Debug, Clone)]
struct PubEntry {
    bucket: TokenBucket,
    last_consume: Instant,
}

/// Soft rate limiter for `…/snapshot` queries (session_pub or anonymous).
#[derive(Debug)]
pub struct SnapshotQueryLimiter {
    by_session_pub: HashMap<Vec<u8>, PubEntry>,
    anonymous: Option<TokenBucket>,
}

impl Default for SnapshotQueryLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl SnapshotQueryLimiter {
    pub fn new() -> Self {
        Self {
            by_session_pub: HashMap::new(),
            anonymous: None,
        }
    }

    pub fn new_shared() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::new()))
    }

    /// `session_pub` must be 32 bytes to use the per-pub bucket; otherwise anonymous.
    pub fn allow(&mut self, session_pub: Option<&[u8]>, now: Instant) -> bool {
        match session_pub {
            Some(pub_bytes) if pub_bytes.len() == 32 => self.allow_pub(pub_bytes, now),
            _ => self.allow_anonymous(now),
        }
    }

    /// Refund one token after a post-allow host failure (e.g. cache rebuild error).
    pub fn refund(&mut self, session_pub: Option<&[u8]>, now: Instant) {
        match session_pub {
            Some(pub_bytes) if pub_bytes.len() == 32 => {
                if let Some(entry) = self.by_session_pub.get_mut(pub_bytes) {
                    entry.bucket.refund_one(now);
                }
            }
            _ => {
                if let Some(bucket) = self.anonymous.as_mut() {
                    bucket.refund_one(now);
                }
            }
        }
    }

    fn allow_anonymous(&mut self, now: Instant) -> bool {
        match self.anonymous.as_mut() {
            Some(bucket) => bucket.try_take(now),
            None => {
                let mut bucket =
                    TokenBucket::new(SNAPSHOT_ANON_CAPACITY, SNAPSHOT_ANON_REFILL_PER_SEC, now);
                let ok = bucket.try_take(now);
                self.anonymous = Some(bucket);
                ok
            }
        }
    }

    fn allow_pub(&mut self, session_pub: &[u8], now: Instant) -> bool {
        if !self.by_session_pub.contains_key(session_pub) && !self.ensure_pub_slot(now) {
            return false;
        }
        match self.by_session_pub.get_mut(session_pub) {
            Some(entry) => {
                if entry.bucket.try_take(now) {
                    entry.last_consume = now;
                    true
                } else {
                    false
                }
            }
            None => {
                let mut bucket =
                    TokenBucket::new(SNAPSHOT_PUB_CAPACITY, SNAPSHOT_PUB_REFILL_PER_SEC, now);
                let ok = bucket.try_take(now);
                if ok {
                    self.by_session_pub.insert(
                        session_pub.to_vec(),
                        PubEntry {
                            bucket,
                            last_consume: now,
                        },
                    );
                }
                ok
            }
        }
    }

    fn ensure_pub_slot(&mut self, now: Instant) -> bool {
        if self.by_session_pub.len() < MAX_SNAPSHOT_PUBS {
            return true;
        }
        self.by_session_pub.retain(|_, entry| {
            now.saturating_duration_since(entry.last_consume) < SNAPSHOT_PUB_IDLE
        });
        self.by_session_pub.len() < MAX_SNAPSHOT_PUBS
    }
}

/// One-slot cache of the expensive sparse `SceneSnapshot` proto (P1-1).
#[derive(Debug, Default)]
pub struct SceneSnapshotCache {
    entry: Option<CachedSceneSnapshot>,
    /// Shared with [`LiveEditLedger::tip_watch`] after first rebuild bind.
    tip_watch: Option<Arc<AtomicU64>>,
}

#[derive(Debug, Clone)]
struct CachedSceneSnapshot {
    scene_rev: u64,
    scene_snapshot: Arc<SceneSnapshot>,
}

/// COW material sampled under a brief `live_edit` lock for lock-free proto build.
struct CowSnapshotMaterial {
    tip: u64,
    host_epoch: u64,
    op_chain_hash: [u8; 32],
    store: SceneStore,
    duplicate_origins: Vec<alchemy_protocol::SimDuplicateOrigin>,
}

impl LiveEditLedger {
    fn cow_snapshot_material(&self) -> CowSnapshotMaterial {
        CowSnapshotMaterial {
            tip: self.tip,
            host_epoch: self.host_epoch,
            op_chain_hash: self.op_chain_hash,
            store: self.store().clone(),
            duplicate_origins: self.export_duplicate_origins(),
        }
    }
}

fn build_scene_snapshot_proto(material: &CowSnapshotMaterial) -> SceneSnapshot {
    let mut proto = RoomSnapshot::from_scene_store(
        &material.store,
        material.host_epoch,
        material.tip,
        material.op_chain_hash,
    )
    .to_proto();
    proto.duplicate_origins = material.duplicate_origins.clone();
    proto
}

impl SceneSnapshotCache {
    pub fn new_shared() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::default()))
    }

    /// Lock-free tip compare against the cached entry (requires prior bind of `tip_watch`).
    pub fn try_cached_hit(&self) -> Option<(u64, SceneSnapshot)> {
        let watch = self.tip_watch.as_ref()?;
        let cached = self.entry.as_ref()?;
        let tip = watch.load(Ordering::Acquire);
        if cached.scene_rev == tip {
            Some((cached.scene_rev, (*cached.scene_snapshot).clone()))
        } else {
            None
        }
    }

    /// Sample COW material under `live_edit` (binds `tip_watch`). Returns `None` on hit.
    fn take_cow_material_if_miss(
        &mut self,
        live_edit: &SharedLiveEdit,
    ) -> Result<Option<CowSnapshotMaterial>, &'static str> {
        let led = live_edit.lock().map_err(|_| "live_edit Mutex poisoned")?;
        if self.tip_watch.is_none() {
            self.tip_watch = Some(led.tip_watch());
        }
        if let Some(cached) = self.entry.as_ref() {
            if cached.scene_rev == led.tip {
                return Ok(None);
            }
        }
        Ok(Some(led.cow_snapshot_material()))
    }

    /// Install a freshly built tip-keyed proto (only if still newer than cache).
    fn store_built(&mut self, scene_rev: u64, scene_snapshot: SceneSnapshot) {
        if self
            .entry
            .as_ref()
            .is_some_and(|e| e.scene_rev >= scene_rev)
        {
            return;
        }
        self.entry = Some(CachedSceneSnapshot {
            scene_rev,
            scene_snapshot: Arc::new(scene_snapshot),
        });
    }

    /// Hit → clone; miss → COW sample under `live_edit`, proto build **outside** both
    /// the ledger Mutex and (via [`Self::resolve`]) the cache Mutex held by the caller.
    pub fn resolve(
        cache: &Mutex<Self>,
        live_edit: &SharedLiveEdit,
    ) -> Result<(u64, SceneSnapshot), &'static str> {
        {
            let guard = cache
                .lock()
                .map_err(|_| "scene_snap_cache Mutex poisoned")?;
            if let Some(hit) = guard.try_cached_hit() {
                return Ok(hit);
            }
        }

        let material = {
            let mut guard = cache
                .lock()
                .map_err(|_| "scene_snap_cache Mutex poisoned")?;
            match guard.take_cow_material_if_miss(live_edit)? {
                None => {
                    // Lost race: another thread filled the tip while we waited.
                    return guard
                        .try_cached_hit()
                        .or_else(|| {
                            guard
                                .entry
                                .as_ref()
                                .map(|e| (e.scene_rev, (*e.scene_snapshot).clone()))
                        })
                        .ok_or("snapshot cache empty after miss race");
                }
                Some(m) => m,
            }
        };

        let scene_rev = material.tip;
        let scene_snapshot = build_scene_snapshot_proto(&material);
        let mut guard = cache
            .lock()
            .map_err(|_| "scene_snap_cache Mutex poisoned")?;
        // If a newer tip landed while we built, serve that instead of a stale rebuild.
        if let Some(cached) = guard.entry.as_ref() {
            if cached.scene_rev > scene_rev {
                return Ok((cached.scene_rev, (*cached.scene_snapshot).clone()));
            }
        }
        guard.store_built(scene_rev, scene_snapshot.clone());
        Ok((scene_rev, scene_snapshot))
    }

    #[cfg(test)]
    fn cached_rev(&self) -> Option<u64> {
        self.entry.as_ref().map(|e| e.scene_rev)
    }
}

/// Parse sealed `SnapshotQueryRequest` plaintext → 32-byte session_pub.
///
/// Fail-closed: decode / length errors are distinct from "no payload" (anonymous).
pub fn session_pub_from_snapshot_query_plain(plain: &[u8]) -> Result<[u8; 32], &'static str> {
    use alchemy_protocol::Message;
    let req = alchemy_protocol::SnapshotQueryRequest::decode(plain)
        .map_err(|_| "snapshot request decode failed")?;
    if req.session_pub.len() != 32 {
        return Err("snapshot request session_pub must be 32 bytes");
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&req.session_pub);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_edit::LiveEditLedger;
    use alchemy_shared_sim::{CrdtOp, OpTimestamp};

    fn seed_ledger(tip: u64, entities: u32) -> SharedLiveEdit {
        let mut led = LiveEditLedger::default();
        led.raise_tip_to(tip);
        led.host_epoch = 1;
        led.op_chain_hash = [7u8; 32];
        for id in 1..=entities {
            let _ = led.store_mut_for_test().apply_sparse(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(id as u64, 0),
                node: id,
                parent: None,
            });
        }
        Arc::new(Mutex::new(led))
    }

    #[test]
    fn cache_hit_skips_live_edit_lock_for_same_tip() {
        let live = seed_ledger(3, 4);
        let cache = Mutex::new(SceneSnapshotCache::default());
        let (rev1, snap1) = SceneSnapshotCache::resolve(&cache, &live).expect("build");
        assert_eq!(rev1, 3);
        assert!(!snap1.nodes.is_empty());
        assert_eq!(cache.lock().unwrap().cached_rev(), Some(3));

        // Hold live_edit across a same-tip query — hit must not block on the Mutex.
        let guard = live.lock().unwrap();
        let (rev2, snap2) = SceneSnapshotCache::resolve(&cache, &live).expect("hit while locked");
        assert_eq!(rev2, 3);
        assert_eq!(snap1.nodes.len(), snap2.nodes.len());
        drop(guard);
    }

    #[test]
    fn tip_advance_rebuilds_from_cow_outside_lock() {
        let live = seed_ledger(1, 2);
        let cache = Mutex::new(SceneSnapshotCache::default());
        let _ = SceneSnapshotCache::resolve(&cache, &live).expect("first");
        {
            let mut led = live.lock().unwrap();
            led.raise_tip_to(2);
            let _ = led.store_mut_for_test().apply_sparse(CrdtOp::SpawnNode {
                ts: OpTimestamp::new(50, 0),
                node: 50,
                parent: None,
            });
        }
        let (rev, snap) = SceneSnapshotCache::resolve(&cache, &live).expect("rebuild");
        assert_eq!(rev, 2);
        assert!(snap.nodes.iter().any(|n| n.entity_id == 50));
        assert_eq!(cache.lock().unwrap().cached_rev(), Some(2));
    }

    #[test]
    fn limiter_per_pub_and_anonymous_independent() {
        let mut lim = SnapshotQueryLimiter::new();
        let t0 = Instant::now();
        let pub_a = [1u8; 32];
        for _ in 0..(SNAPSHOT_PUB_CAPACITY as u32) {
            assert!(lim.allow(Some(&pub_a), t0));
        }
        assert!(!lim.allow(Some(&pub_a), t0));
        // Anonymous still has its own budget.
        assert!(lim.allow(None, t0));
        // Fresh pub still allowed.
        assert!(lim.allow(Some(&[2u8; 32]), t0));
    }

    #[test]
    fn limiter_anonymous_exhausts() {
        let mut lim = SnapshotQueryLimiter::new();
        let t0 = Instant::now();
        for _ in 0..(SNAPSHOT_ANON_CAPACITY as u32) {
            assert!(lim.allow(None, t0));
        }
        assert!(!lim.allow(None, t0));
        let t1 = t0 + Duration::from_secs(1);
        assert!(lim.allow(None, t1));
    }

    #[test]
    fn session_pub_from_plain_accepts_32() {
        use alchemy_protocol::Message;
        let req = alchemy_protocol::SnapshotQueryRequest {
            session_pub: vec![9u8; 32],
        };
        let got = session_pub_from_snapshot_query_plain(&req.encode_to_vec()).unwrap();
        assert_eq!(got, [9u8; 32]);
        assert!(session_pub_from_snapshot_query_plain(&[]).is_err());
        assert!(session_pub_from_snapshot_query_plain(&[1, 2, 3]).is_err());
    }
}
