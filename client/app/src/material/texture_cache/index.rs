//! GPU-independent deterministic LRU + VRAM ceiling index for `Texture2D` assets (s-1042).

use std::collections::HashMap;

use super::decode::TextureCacheKey;

struct CacheEntry<V> {
    value: V,
    vram_bytes: usize,
    last_used_tick: u64,
}

/// GPU-independent deterministic LRU + VRAM ceiling index keyed by [`TextureCacheKey`] (s-1042).
// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
pub struct TextureCacheIndex<V> {
    entries: HashMap<TextureCacheKey, CacheEntry<V>>,
    access_clock: u64,
    total_vram_bytes: usize,
    max_entries: usize,
    max_vram_bytes: usize,
}

// 未結線 (s-1042): s-1044 で lilToon テクスチャスロット描画パスへ結線
#[allow(dead_code)]
impl<V> TextureCacheIndex<V> {
    /// Create a new bounded LRU index.
    #[must_use]
    pub fn new(max_entries: usize, max_vram_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            access_clock: 0,
            total_vram_bytes: 0,
            max_entries,
            max_vram_bytes,
        }
    }

    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    #[must_use]
    pub fn total_vram_bytes(&self) -> usize {
        self.total_vram_bytes
    }

    #[inline]
    #[must_use]
    pub fn max_vram_bytes(&self) -> usize {
        self.max_vram_bytes
    }

    #[inline]
    #[must_use]
    pub fn contains_key(&self, key: &TextureCacheKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Borrow `key` without updating LRU recency.
    #[inline]
    #[must_use]
    pub fn get(&self, key: &TextureCacheKey) -> Option<&V> {
        self.entries.get(key).map(|entry| &entry.value)
    }

    /// Refresh LRU recency for `key` if present, returning whether it was resident.
    pub fn touch(&mut self, key: &TextureCacheKey) -> bool {
        let Some(entry) = self.entries.get_mut(key) else {
            return false;
        };
        self.access_clock = self.access_clock.saturating_add(1);
        entry.last_used_tick = self.access_clock;
        true
    }

    /// Look up `key`, refreshing its LRU timestamp on hit.
    pub fn get_mut(&mut self, key: &TextureCacheKey) -> Option<&V> {
        if !self.touch(key) {
            return None;
        }
        self.get(key)
    }

    /// Check whether an entry of `vram_bytes` can be admitted under current caps.
    #[inline]
    #[must_use]
    pub fn can_admit(&self, vram_bytes: usize) -> bool {
        self.max_entries > 0 && vram_bytes <= self.max_vram_bytes
    }

    /// Insert `value` with `vram_bytes`, evicting least-recently-used entries until caps hold.
    ///
    /// Returns `false` (fail-closed, no mutation) when `max_entries == 0` or
    /// `vram_bytes > max_vram_bytes`.
    pub fn insert(&mut self, key: TextureCacheKey, value: V, vram_bytes: usize) -> bool {
        if !self.can_admit(vram_bytes) {
            return false;
        }
        if let Some(prev) = self.entries.remove(&key) {
            self.total_vram_bytes = self.total_vram_bytes.saturating_sub(prev.vram_bytes);
        }
        while self.entries.len() >= self.max_entries
            || self
                .total_vram_bytes
                .checked_add(vram_bytes)
                .is_none_or(|sum| sum > self.max_vram_bytes)
        {
            let Some(victim_key) = self.lru_victim_key() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&victim_key) {
                self.total_vram_bytes = self.total_vram_bytes.saturating_sub(evicted.vram_bytes);
            }
        }
        self.access_clock = self.access_clock.saturating_add(1);
        self.total_vram_bytes = self.total_vram_bytes.saturating_add(vram_bytes);
        self.entries.insert(
            key,
            CacheEntry {
                value,
                vram_bytes,
                last_used_tick: self.access_clock,
            },
        );
        true
    }

    /// Remove a single entry if present.
    pub fn remove(&mut self, key: &TextureCacheKey) -> Option<V> {
        let removed = self.entries.remove(key)?;
        self.total_vram_bytes = self.total_vram_bytes.saturating_sub(removed.vram_bytes);
        Some(removed.value)
    }

    /// Evict all cached entries and reset VRAM accounting.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_vram_bytes = 0;
    }

    fn lru_victim_key(&self) -> Option<TextureCacheKey> {
        self.entries
            .iter()
            .min_by_key(|(k, e)| (e.last_used_tick, k.blake3, k.color_space.as_u32()))
            .map(|(k, _)| *k)
    }
}
