//! Lazy, bounded catalog thumbnail cache and atlas slot allocator (s-992).
//!
//! Guarantees:
//! - Only visible catalog rows on an authenticated Home / MainHub view trigger thumbnail fetches.
//!   Unauthenticated / pre-sign-in boot paths never enqueue thumbnail work.
//! - Every candidate `thumbnail_uri` is checked fail-closed via
//!   [`crate::api::assets_fetch::validate_catalog_thumbnail_uri`] against the connected
//!   `assets_url` *before* spawning any worker; arbitrary external URLs are rejected with zero
//!   HTTP requests.
//! - Atlas memory is strictly bounded to [`THUMBNAIL_CACHE_MAX_ENTRIES`] logical entries inside
//!   the fixed `512×512` RGBA8 atlas (`64×64` tiles = `16 KiB` / tile; `≤ 512 KiB` active).
//! - Terminal negative entries (`Failed` / `Rejected`) are also bounded to
//!   [`THUMBNAIL_TERMINAL_CACHE_MAX_ENTRIES`] with LRU eviction so long sessions never grow
//!   unboundedly.
//! - Entries are keyed by `(room_id, thumbnail_uri)` and scoped by a monotonic `scope_epoch`.
//!   Scrolling, operator/connection switches, catalog clears, and logout bump `scope_epoch` or
//!   project strictly by `(room_id, thumbnail_uri)` so stale or cross-member thumbnails never
//!   bleed into another card or account; logout / switch also requests a full GPU atlas clear.
//! - Worker thread spawn failures never leak `in_flight_count` or leave stale `InFlight` entries.
//!
//! Non-guarantees:
//! - Persistent disk caching across restarts; automatic retry of failed/corrupt thumbnails
//!   within the same session scope; fetching arbitrary external URLs.

mod cache;
#[cfg(test)]
mod tests;

pub use cache::{CatalogThumbnailCache, ThumbnailDirtyTile};
#[cfg(test)]
pub use cache::{
    ThumbnailFetchOutcome, ThumbnailKey, THUMBNAIL_CACHE_MAX_ENTRIES,
    THUMBNAIL_MAX_CONCURRENT_FETCHES, THUMBNAIL_TERMINAL_CACHE_MAX_ENTRIES,
};
