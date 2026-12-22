//! Unit tests for [`super::CatalogThumbnailCache`] (s-992).

use super::*;
use crate::api::assets_fetch::{THUMBNAIL_TILE_RGBA_BYTES, THUMBNAIL_TILE_SIZE};
use crate::system_ui::{RoomSession, WorldsCatalogRow};

const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn solid_tile(r: u8, g: u8, b: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(THUMBNAIL_TILE_RGBA_BYTES);
    for _ in 0..(THUMBNAIL_TILE_SIZE * THUMBNAIL_TILE_SIZE) {
        out.extend_from_slice(&[r, g, b, 255]);
    }
    out
}

#[test]
fn s992_pre_auth_and_external_urls_never_spawn_fetches() {
    let mut cache = CatalogThumbnailCache::new();
    let rows = vec![
        WorldsCatalogRow::new("r1", "public", "joinable", "o1")
            .with_thumbnail_uri(Some(&format!("alch:///blob/{HASH_A}"))),
        WorldsCatalogRow::new("r2", "public", "joinable", "o2")
            .with_thumbnail_uri(Some("https://evil.example.org/x.png")),
        WorldsCatalogRow::new("r3", "public", "joinable", "o3")
            .with_thumbnail_uri(Some(&format!("alch://evil.example.org/blob/{HASH_B}"))),
    ];

    let mut spawned = Vec::new();
    // 1. Pre-auth (`allow_fetch == false`) -> zero fetches.
    cache.sync_visible_rows_with(
        &rows,
        "https://assets.example.com",
        Some("tok"),
        false,
        |_ep, key, _, _| {
            spawned.push(key);
            true
        },
    );
    assert!(spawned.is_empty());

    // 2. Missing token -> zero fetches.
    cache.sync_visible_rows_with(
        &rows[..1],
        "https://assets.example.com",
        None,
        true,
        |_ep, key, _, _| {
            spawned.push(key);
            true
        },
    );
    assert!(spawned.is_empty());

    // 3. Authenticated -> only permitted `alch://` row spawns; external / foreign rejected with zero HTTP.
    cache.sync_visible_rows_with(
        &rows,
        "https://assets.example.com",
        Some("tok"),
        true,
        |_ep, key, _, _| {
            spawned.push(key);
            true
        },
    );
    assert_eq!(spawned.len(), 1);
    assert_eq!(spawned[0].room_id, "r1");
}

#[test]
fn s992_spawn_failure_never_leaks_in_flight_budget_or_jams_cache() {
    let mut cache = CatalogThumbnailCache::new();
    let uri_a = format!("alch:///blob/{HASH_A}");
    let rows =
        vec![WorldsCatalogRow::new("room-a", "public", "joinable", "o")
            .with_thumbnail_uri(Some(&uri_a))];

    // Repeated thread spawn failures must not consume in_flight slots or poison the entry.
    for _ in 0..(THUMBNAIL_MAX_CONCURRENT_FETCHES + 3) {
        cache.sync_visible_rows_with(
            &rows,
            "https://assets.example.com",
            Some("tok"),
            true,
            |_ep, _key, _, _| false,
        );
        assert_eq!(cache.in_flight_count(), 0);
    }

    // Subsequent successful spawn proceeds normally.
    let mut spawned = 0usize;
    cache.sync_visible_rows_with(
        &rows,
        "https://assets.example.com",
        Some("tok"),
        true,
        |_ep, _key, _, _| {
            spawned += 1;
            true
        },
    );
    assert_eq!(spawned, 1);
    assert_eq!(cache.in_flight_count(), 1);
}

#[test]
fn s992_boundary_clear_drops_cache_stale_completions_and_requests_gpu_clear() {
    let mut cache = CatalogThumbnailCache::new();
    let uri_a = format!("alch:///blob/{HASH_A}");
    let rows = vec![
        WorldsCatalogRow::new("room-a", "public", "joinable", "owner-a")
            .with_thumbnail_uri(Some(&uri_a)),
    ];

    let mut spawned_epoch = 0u64;
    cache.sync_visible_rows_with(
        &rows,
        "https://assets.example.com",
        Some("tok-alice"),
        true,
        |ep, _, _, _| {
            spawned_epoch = ep;
            true
        },
    );
    assert_eq!(cache.in_flight_count(), 1);

    // Logout / operator switch while fetch is in flight.
    cache.clear_for_boundary_change();
    assert_eq!(cache.in_flight_count(), 0);
    assert!(cache.scope_epoch() > spawned_epoch);

    // Stale completion from previous account / operator must be dropped.
    let applied = cache.apply_outcome(ThumbnailFetchOutcome {
        scope_epoch: spawned_epoch,
        key: ThumbnailKey::new("room-a", &uri_a),
        result: Ok(solid_tile(255, 0, 0)),
    });
    assert!(!applied);
    assert_eq!(cache.ready_count(), 0);

    // GPU clear flag is raised so VRAM is wiped.
    let (clear, dirty) = cache.take_gpu_updates();
    assert!(clear);
    assert!(dirty.is_empty());
}

#[test]
fn s992_cache_enforces_entry_cap_via_lru_eviction_and_does_not_bleed_across_cards() {
    let mut cache = CatalogThumbnailCache::new();
    let mut room = RoomSession::default();

    // Fill more than THUMBNAIL_CACHE_MAX_ENTRIES unique rooms.
    for i in 0..(THUMBNAIL_CACHE_MAX_ENTRIES + 6) {
        let hash = format!("{i:064x}");
        let uri = format!("alch:///blob/{hash}");
        let rows = vec![
            WorldsCatalogRow::new(format!("room-{i}"), "public", "joinable", "o")
                .with_thumbnail_uri(Some(&uri)),
        ];
        let mut ep = 0u64;
        cache.sync_visible_rows_with(
            &rows,
            "https://assets.example.com",
            Some("tok"),
            true,
            |e, _, _, _| {
                ep = e;
                true
            },
        );
        assert!(cache.apply_outcome(ThumbnailFetchOutcome {
            scope_epoch: ep,
            key: ThumbnailKey::new(format!("room-{i}"), &uri),
            result: Ok(solid_tile((i & 0xff) as u8, 80, 160)),
        }));
        assert!(cache.ready_count() <= THUMBNAIL_CACHE_MAX_ENTRIES);
    }

    // Only the latest THUMBNAIL_CACHE_MAX_ENTRIES remain; room-0 was evicted.
    assert_eq!(cache.ready_count(), THUMBNAIL_CACHE_MAX_ENTRIES);

    // Project onto a scrolled catalog showing only room-35 and a card with no thumbnail.
    let uri_35 = format!("alch:///blob/{:064x}", 35usize);
    room.worlds_rooms = vec![
        WorldsCatalogRow::new("room-35", "public", "joinable", "o")
            .with_thumbnail_uri(Some(&uri_35)),
        WorldsCatalogRow::new("room-no-thumb", "public", "joinable", "o"),
    ];
    assert!(cache.apply_to_dash_state(&mut room));
    assert_eq!(
        room.worlds_thumbnail_uvs
            .get("room-35")
            .map(|(u, _)| u.as_str()),
        Some(uri_35.as_str())
    );
    assert_eq!(room.worlds_thumbnail_uvs.len(), 1);
    // Steady-state re-projection returns false (no redundant rebuild).
    assert!(!cache.apply_to_dash_state(&mut room));
}

#[test]
fn s992_terminal_negative_entries_are_bounded_by_lru_cap() {
    let mut cache = CatalogThumbnailCache::new();

    for i in 0..(THUMBNAIL_TERMINAL_CACHE_MAX_ENTRIES + 20) {
        let rows = vec![
            WorldsCatalogRow::new(format!("bad-{i}"), "public", "joinable", "o")
                .with_thumbnail_uri(Some(&format!("https://evil.example.org/{i}.png"))),
        ];
        cache.sync_visible_rows_with(
            &rows,
            "https://assets.example.com",
            Some("tok"),
            true,
            |_ep, _key, _, _| true,
        );
        assert!(cache.terminal_count() <= THUMBNAIL_TERMINAL_CACHE_MAX_ENTRIES);
    }
    assert_eq!(cache.terminal_count(), THUMBNAIL_TERMINAL_CACHE_MAX_ENTRIES);
}
