//! Bounded, epoch-scoped [`CatalogThumbnailCache`] implementation and atlas slot allocator (s-992).

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};

use crate::api::assets_fetch::{
    fetch_catalog_thumbnail_rgba_checked, validate_catalog_thumbnail_uri, ThumbnailFetchError,
    THUMBNAIL_TILE_RGBA_BYTES, THUMBNAIL_TILE_SIZE,
};
use crate::system_ui::{RoomSession, WorldsCatalogRow};

/// Fixed thumbnail atlas edge length (must match `spatial_lens::gpu::atlas::THUMBNAIL_ATLAS_SIZE`).
pub const THUMBNAIL_ATLAS_SIZE: u32 = 512;
/// Tiles per row / column in the `512×512` atlas (`8 × 8 = 64` physical tiles).
pub const THUMBNAIL_ATLAS_GRID: u32 = THUMBNAIL_ATLAS_SIZE / THUMBNAIL_TILE_SIZE;
/// Hard cap on cached ready thumbnails in RAM / atlas slots (32 × 16 KiB = 512 KiB).
pub const THUMBNAIL_CACHE_MAX_ENTRIES: usize = 32;
/// Hard cap on cached negative (`Failed` / `Rejected`) entries to bound HashMap memory.
pub const THUMBNAIL_TERMINAL_CACHE_MAX_ENTRIES: usize = 128;
/// Maximum concurrent background HTTP fetches at any moment.
pub const THUMBNAIL_MAX_CONCURRENT_FETCHES: usize = 4;

/// Cache key binding a thumbnail strictly to both its room and its exact URI.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThumbnailKey {
    pub room_id: String,
    pub uri: String,
}

impl ThumbnailKey {
    pub fn new(room_id: impl Into<String>, uri: impl Into<String>) -> Self {
        Self {
            room_id: room_id.into(),
            uri: uri.into(),
        }
    }
}

/// Dirty RGBA8 tile patch queued for upload to `SpatialLensGpu`'s `@binding(8)` atlas.
#[derive(Clone, Debug)]
pub struct ThumbnailDirtyTile {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Completion message sent from a background thumbnail fetch worker.
#[derive(Debug)]
pub struct ThumbnailFetchOutcome {
    pub scope_epoch: u64,
    pub key: ThumbnailKey,
    pub result: Result<Vec<u8>, ThumbnailFetchError>,
}

#[derive(Clone, Debug)]
enum EntryState {
    InFlight,
    Ready { uv: [f32; 4], last_used: u64 },
    Failed { last_used: u64 },
    Rejected { last_used: u64 },
}

impl EntryState {
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Failed { .. } | Self::Rejected { .. })
    }
}

/// Bounded, epoch-scoped catalog thumbnail cache and lazy fetch scheduler (s-992).
pub struct CatalogThumbnailCache {
    scope_epoch: u64,
    lru_clock: u64,
    in_flight_count: usize,
    /// Two-level map `room_id -> (uri -> EntryState)` for zero-allocation steady-state lookups.
    entries: HashMap<String, HashMap<String, EntryState>>,
    terminal_count: usize,
    slot_owners: Vec<Option<ThumbnailKey>>,
    dirty_tiles: Vec<ThumbnailDirtyTile>,
    needs_gpu_clear: bool,
    tx: Sender<ThumbnailFetchOutcome>,
    rx: Receiver<ThumbnailFetchOutcome>,
}

impl Default for CatalogThumbnailCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CatalogThumbnailCache {
    /// Create an empty thumbnail cache bounded to [`THUMBNAIL_CACHE_MAX_ENTRIES`] slots.
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            scope_epoch: 1,
            lru_clock: 0,
            in_flight_count: 0,
            entries: HashMap::new(),
            terminal_count: 0,
            slot_owners: vec![None; THUMBNAIL_CACHE_MAX_ENTRIES],
            dirty_tiles: Vec::new(),
            needs_gpu_clear: false,
            tx,
            rx,
        }
    }

    /// Current monotonic scope epoch (bumped on logout / operator switch / clear).
    #[cfg(test)]
    pub fn scope_epoch(&self) -> u64 {
        self.scope_epoch
    }

    /// Number of ready entries currently held in the bounded cache.
    #[cfg(test)]
    pub fn ready_count(&self) -> usize {
        self.entries
            .values()
            .flat_map(|m| m.values())
            .filter(|st| matches!(st, EntryState::Ready { .. }))
            .count()
    }

    /// Number of cached negative (`Failed` / `Rejected`) entries currently tracked.
    #[cfg(test)]
    pub fn terminal_count(&self) -> usize {
        self.terminal_count
    }

    /// Number of currently tracked in-flight fetches.
    #[cfg(test)]
    pub fn in_flight_count(&self) -> usize {
        self.in_flight_count
    }

    /// Drop every cached thumbnail, invalidate all in-flight work, and schedule a GPU atlas clear.
    ///
    /// Must be called on logout, connection / operator switch, or mismatch reset so no previous
    /// member's or operator's thumbnails remain in RAM or GPU VRAM.
    pub fn clear_for_boundary_change(&mut self) {
        self.scope_epoch = self.scope_epoch.wrapping_add(1);
        self.in_flight_count = 0;
        self.entries.clear();
        self.terminal_count = 0;
        self.slot_owners.fill(None);
        self.dirty_tiles.clear();
        self.needs_gpu_clear = true;
        // Drain any already-queued completions from the old epoch immediately.
        while self.rx.try_recv().is_ok() {}
    }

    /// Inspect visible catalog rows and lazily schedule permitted thumbnail fetches (production).
    ///
    /// Never schedules any fetch when `allow_fetch` is `false` (pre-sign-in / non-MainHub),
    /// `access_token` is absent/empty, or `shared.assets_operator_gate` blocks Bearer sends (s-1101).
    pub fn sync_visible_rows(
        &mut self,
        shared: &std::sync::Arc<crate::scene::SharedState>,
        visible_rows: &[WorldsCatalogRow],
        connected_assets_url: &str,
        access_token: Option<&str>,
        allow_fetch: bool,
    ) {
        if shared
            .check_assets_bearer_allowed(connected_assets_url)
            .is_err()
        {
            return;
        }
        let tx = self.tx.clone();
        let shared_for_spawn = std::sync::Arc::clone(shared);
        self.sync_visible_rows_with(
            visible_rows,
            connected_assets_url,
            access_token,
            allow_fetch,
            move |scope_epoch, key, assets_url, token| {
                let tx = tx.clone();
                let shared_worker = std::sync::Arc::clone(&shared_for_spawn);
                std::thread::Builder::new()
                    .name("catalog-thumb".into())
                    .spawn(move || {
                        let result = fetch_catalog_thumbnail_rgba_checked(
                            &shared_worker.assets_operator_gate,
                            &assets_url,
                            &key.uri,
                            &token,
                        );
                        let _ = tx.send(ThumbnailFetchOutcome {
                            scope_epoch,
                            key,
                            result,
                        });
                    })
                    .is_ok()
            },
        );
    }

    /// Deterministic seam for [`Self::sync_visible_rows`] allowing tests to inject a mock spawner.
    ///
    /// `spawn_fetch` returns `true` when the worker was successfully launched; returning `false`
    /// leaves `in_flight_count` and cache state untouched so transient spawn failures never jam.
    pub fn sync_visible_rows_with<F>(
        &mut self,
        visible_rows: &[WorldsCatalogRow],
        connected_assets_url: &str,
        access_token: Option<&str>,
        allow_fetch: bool,
        mut spawn_fetch: F,
    ) where
        F: FnMut(u64, ThumbnailKey, String, String) -> bool,
    {
        if !allow_fetch {
            return;
        }
        let Some(token) = access_token.map(str::trim).filter(|t| !t.is_empty()) else {
            return;
        };

        for row in visible_rows {
            let Some(uri) = row
                .thumbnail_uri
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if let Some(state) = self
                .entries
                .get_mut(row.room_id.as_str())
                .and_then(|m| m.get_mut(uri))
            {
                match state {
                    EntryState::Ready { last_used, .. }
                    | EntryState::Failed { last_used }
                    | EntryState::Rejected { last_used } => {
                        self.lru_clock = self.lru_clock.wrapping_add(1);
                        *last_used = self.lru_clock;
                    }
                    EntryState::InFlight => {}
                }
                continue;
            }

            if validate_catalog_thumbnail_uri(uri, connected_assets_url).is_err() {
                self.lru_clock = self.lru_clock.wrapping_add(1);
                let tick = self.lru_clock;
                self.insert_terminal(
                    ThumbnailKey::new(&row.room_id, uri),
                    EntryState::Rejected { last_used: tick },
                );
                continue;
            }

            if self.in_flight_count >= THUMBNAIL_MAX_CONCURRENT_FETCHES {
                break;
            }

            let key = ThumbnailKey::new(&row.room_id, uri);
            if spawn_fetch(
                self.scope_epoch,
                key.clone(),
                connected_assets_url.to_string(),
                token.to_string(),
            ) {
                self.in_flight_count += 1;
                self.insert_entry(key, EntryState::InFlight);
            }
        }
    }

    /// Drain completed background fetches and update atlas slots. Returns `true` if any state changed.
    pub fn poll_completed(&mut self) -> bool {
        let mut changed = false;
        while let Ok(outcome) = self.rx.try_recv() {
            if self.apply_outcome(outcome) {
                changed = true;
            }
        }
        changed
    }

    /// Apply one [`ThumbnailFetchOutcome`] (used by [`Self::poll_completed`] and unit tests).
    pub fn apply_outcome(&mut self, outcome: ThumbnailFetchOutcome) -> bool {
        if outcome.scope_epoch != self.scope_epoch {
            return false;
        }
        if matches!(
            self.get_entry(&outcome.key.room_id, &outcome.key.uri),
            Some(EntryState::InFlight)
        ) {
            self.in_flight_count = self.in_flight_count.saturating_sub(1);
        } else {
            return false;
        }

        match outcome.result {
            Ok(rgba) if rgba.len() == THUMBNAIL_TILE_RGBA_BYTES => {
                let slot = self.allocate_slot_for(&outcome.key);
                let (x, y, uv) = tile_rect_and_uv(slot);
                self.lru_clock = self.lru_clock.wrapping_add(1);
                self.insert_entry(
                    outcome.key.clone(),
                    EntryState::Ready {
                        uv,
                        last_used: self.lru_clock,
                    },
                );
                self.slot_owners[slot as usize] = Some(outcome.key);
                self.dirty_tiles.push(ThumbnailDirtyTile {
                    x,
                    y,
                    w: THUMBNAIL_TILE_SIZE,
                    h: THUMBNAIL_TILE_SIZE,
                    rgba,
                });
                true
            }
            Ok(_) | Err(_) => {
                self.lru_clock = self.lru_clock.wrapping_add(1);
                let tick = self.lru_clock;
                self.insert_terminal(outcome.key, EntryState::Failed { last_used: tick });
                false
            }
        }
    }

    /// Project ready UVs for the current `room.worlds_rooms` rows into `room.worlds_thumbnail_uvs`.
    ///
    /// Performs a zero-allocation steady-state diff first and only mutates `room.worlds_thumbnail_uvs`
    /// when the projected set actually changed (caller should trigger `ui.rebuild()`).
    pub fn apply_to_dash_state(&self, room: &mut RoomSession) -> bool {
        if !self.needs_projection(room) {
            return false;
        }
        room.worlds_thumbnail_uvs.clear();
        for row in &room.worlds_rooms {
            let Some(uri) = row
                .thumbnail_uri
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if let Some(EntryState::Ready { uv, .. }) = self.get_entry(&row.room_id, uri) {
                room.worlds_thumbnail_uvs
                    .insert(row.room_id.clone(), (uri.to_string(), *uv));
            }
        }
        true
    }

    /// Zero-allocation check for whether `room.worlds_thumbnail_uvs` differs from current ready entries.
    fn needs_projection(&self, room: &RoomSession) -> bool {
        let mut expected_count = 0usize;
        for row in &room.worlds_rooms {
            let Some(uri) = row
                .thumbnail_uri
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if let Some(EntryState::Ready { uv, .. }) = self.get_entry(&row.room_id, uri) {
                expected_count += 1;
                match room.worlds_thumbnail_uvs.get(&row.room_id) {
                    Some((cur_uri, cur_uv)) if cur_uri == uri && cur_uv == uv => {}
                    _ => return true,
                }
            }
        }
        expected_count != room.worlds_thumbnail_uvs.len()
    }

    /// Take pending GPU clear flag and dirty RGBA tiles for upload to `SpatialLensGpu`.
    pub fn take_gpu_updates(&mut self) -> (bool, Vec<ThumbnailDirtyTile>) {
        let clear = std::mem::take(&mut self.needs_gpu_clear);
        let dirty = std::mem::take(&mut self.dirty_tiles);
        (clear, dirty)
    }

    fn get_entry(&self, room_id: &str, uri: &str) -> Option<&EntryState> {
        self.entries.get(room_id).and_then(|m| m.get(uri))
    }

    fn insert_entry(&mut self, key: ThumbnailKey, state: EntryState) {
        let new_is_terminal = state.is_terminal();
        let prev = self
            .entries
            .entry(key.room_id)
            .or_default()
            .insert(key.uri, state);
        if prev.as_ref().is_some_and(EntryState::is_terminal) {
            self.terminal_count = self.terminal_count.saturating_sub(1);
        }
        if new_is_terminal {
            self.terminal_count += 1;
        }
    }

    fn remove_entry(&mut self, room_id: &str, uri: &str) {
        let mut remove_room = false;
        if let Some(uris) = self.entries.get_mut(room_id) {
            if let Some(prev) = uris.remove(uri) {
                if prev.is_terminal() {
                    self.terminal_count = self.terminal_count.saturating_sub(1);
                }
            }
            remove_room = uris.is_empty();
        }
        if remove_room {
            self.entries.remove(room_id);
        }
    }

    fn insert_terminal(&mut self, key: ThumbnailKey, state: EntryState) {
        if self.terminal_count >= THUMBNAIL_TERMINAL_CACHE_MAX_ENTRIES {
            self.evict_oldest_terminal();
        }
        self.insert_entry(key, state);
    }

    fn evict_oldest_terminal(&mut self) {
        let mut victim: Option<(String, String)> = None;
        let mut oldest_tick: u64 = u64::MAX;
        for (room_id, uris) in &self.entries {
            for (uri, state) in uris {
                let tick = match state {
                    EntryState::Failed { last_used } | EntryState::Rejected { last_used } => {
                        *last_used
                    }
                    _ => continue,
                };
                if tick < oldest_tick {
                    oldest_tick = tick;
                    victim = Some((room_id.clone(), uri.clone()));
                }
            }
        }
        if let Some((room_id, uri)) = victim {
            self.remove_entry(&room_id, &uri);
        }
    }

    fn allocate_slot_for(&mut self, incoming: &ThumbnailKey) -> u16 {
        // Reuse existing slot if this key already owns one (defensive).
        for (idx, owner) in self.slot_owners.iter().enumerate() {
            if owner.as_ref() == Some(incoming) {
                return idx as u16;
            }
        }
        // Prefer any free slot first.
        for (idx, owner) in self.slot_owners.iter().enumerate() {
            if owner.is_none() {
                return idx as u16;
            }
        }
        // Evict the least-recently-used ready entry so total cached tiles never exceed cap.
        let mut victim_slot: usize = 0;
        let mut oldest_tick: u64 = u64::MAX;
        for (idx, owner) in self.slot_owners.iter().enumerate() {
            let tick = owner
                .as_ref()
                .and_then(|k| match self.get_entry(&k.room_id, &k.uri) {
                    Some(EntryState::Ready { last_used, .. }) => Some(*last_used),
                    _ => None,
                })
                .unwrap_or(0);
            if tick < oldest_tick {
                oldest_tick = tick;
                victim_slot = idx;
            }
        }
        if let Some(old_key) = self.slot_owners[victim_slot].take() {
            self.remove_entry(&old_key.room_id, &old_key.uri);
        }
        victim_slot as u16
    }
}

/// Compute pixel origin `(x, y)` and normalized UV `[u0, v0, u1, v1]` for one atlas slot.
pub fn tile_rect_and_uv(slot: u16) -> (u32, u32, [f32; 4]) {
    let col = u32::from(slot) % THUMBNAIL_ATLAS_GRID;
    let row = u32::from(slot) / THUMBNAIL_ATLAS_GRID;
    let x = col * THUMBNAIL_TILE_SIZE;
    let y = row * THUMBNAIL_TILE_SIZE;
    let inv = 1.0 / (THUMBNAIL_ATLAS_SIZE as f32);
    // Inset by 0.5 texel so linear filtering never bleeds across neighboring tiles.
    let u0 = (x as f32 + 0.5) * inv;
    let v0 = (y as f32 + 0.5) * inv;
    let u1 = ((x + THUMBNAIL_TILE_SIZE) as f32 - 0.5) * inv;
    let v1 = ((y + THUMBNAIL_TILE_SIZE) as f32 - 0.5) * inv;
    (x, y, [u0, v0, u1, v1])
}
