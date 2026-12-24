//! Generation-gated `Texture2D` async fetch queue, deduplication, failure cache, and GPU upload handoff (s-1102).
//!
//! Guarantees:
//! - Duplicate fetch suppression per `(blake3, color_space)` key while enqueued or already loaded.
//! - Failure cache prevents runaway retry loops on broken/unauthorized/over-budget textures until
//!   room Leave, host-generation reset, or endpoint switch clears the session state.
//! - Generation gating against an independent `fetch_generation` (advanced on Leave,
//!   host-generation reset, and endpoint switch — unaffected by GLB-only `ClearMeshes`) + active
//!   `wire_cap` discards late background decode completions from prior sessions.
//! - CPU RAM for pending uploads is bounded by `TEXTURE_CACHE_DEFAULT_MAX_VRAM_BYTES` (128 MiB)
//!   and `TEXTURE_CACHE_DEFAULT_MAX_ENTRIES` (128).
//! - Multi-surface safe (`Desktop` + `XR`): decoded RGBA8 buffers are shared via `Arc` and polled
//!   per-surface using `(clear_epoch, last_seq)` cursors without copying pixel data.
//!
//! Non-guarantees:
//! - HTTP transport (`api::assets_fetch`) or wgpu texture allocation (`scene::gpu::frame_sync`).

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use crate::api::assets_fetch::asset_uri_authority_allowed;
use crate::material::{
    DecodedTextureRgba, TextureCacheKey, TEXTURE_CACHE_DEFAULT_MAX_ENTRIES,
    TEXTURE_CACHE_DEFAULT_MAX_VRAM_BYTES,
};

use super::state::SharedState;

/// Background fetch job sent to the `texture-fetch` worker thread (s-1102).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureFetchJob {
    pub key: TextureCacheKey,
    pub uri: String,
    pub generation: u64,
}

/// Bounded generation-fenced pending upload queue and deduplication state for `Texture2D` (s-1102).
#[derive(Default)]
pub struct PendingTextureState {
    /// Independent session generation for `Texture2D` fetches (bumped on Leave / host-generation
    /// reset / endpoint switch; NOT bumped by GLB-only `ClearMeshes`).
    fetch_generation: u64,
    clear_epoch: u64,
    next_seq: u64,
    uploads: VecDeque<(u64, TextureCacheKey, Arc<DecodedTextureRgba>)>,
    uploads_total_bytes: usize,
    enqueued_keys: HashSet<TextureCacheKey>,
    loaded_keys: HashSet<TextureCacheKey>,
    failed_keys: HashSet<TextureCacheKey>,
}

impl PendingTextureState {
    fn clear_and_bump_epoch(&mut self) {
        self.fetch_generation = self.fetch_generation.wrapping_add(1);
        self.clear_epoch = self.clear_epoch.wrapping_add(1);
        self.next_seq = 0;
        self.uploads.clear();
        self.uploads_total_bytes = 0;
        self.enqueued_keys.clear();
        self.loaded_keys.clear();
        self.failed_keys.clear();
    }

    fn evict_uploads_for_budget(&mut self, incoming_bytes: usize) {
        while self.uploads.len() >= TEXTURE_CACHE_DEFAULT_MAX_ENTRIES
            || self.uploads_total_bytes.saturating_add(incoming_bytes)
                > TEXTURE_CACHE_DEFAULT_MAX_VRAM_BYTES
        {
            let Some((_, _, evicted)) = self.uploads.pop_front() else {
                break;
            };
            self.uploads_total_bytes = self.uploads_total_bytes.saturating_sub(evicted.rgba.len());
        }
    }
}

/// Result returned by [`SharedState::poll_pending_texture_uploads`] for one `SceneGpu` surface.
pub(crate) struct PolledTextureUploads {
    pub clear_gpu_cache: bool,
    pub uploads: Vec<(TextureCacheKey, Arc<DecodedTextureRgba>)>,
}

impl SharedState {
    /// Install or clear the active `texture-fetch` worker sender (s-1102).
    ///
    /// Installing a sender immediately scans `scene_store` for live `Texture2D` components
    /// (e.g. from an initial snapshot received right as the room bus starts).
    pub(crate) fn set_texture_fetch_tx(
        &self,
        tx: Option<std::sync::mpsc::SyncSender<TextureFetchJob>>,
    ) {
        let installed = tx.is_some();
        if let Ok(mut slot) = self.texture_fetch_tx.lock() {
            *slot = tx;
        }
        if let Ok(mut st) = self.pending_textures.lock() {
            st.enqueued_keys.clear();
        }
        if installed {
            let store = self.scene_store.load();
            self.enqueue_texture_2d_fetches_from_store(&store);
        }
    }

    /// Current `Texture2D` session generation (for tests and worker gating).
    #[cfg(test)]
    pub(crate) fn texture_fetch_generation(&self) -> u64 {
        self.pending_textures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .fetch_generation
    }

    /// True when `job_generation` still matches the active `Texture2D` session and `wire_cap` is live.
    pub(crate) fn texture_fetch_apply_allowed(&self, job_generation: u64) -> bool {
        let current = self
            .pending_textures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .fetch_generation;
        current == job_generation && self.wire_cap().is_some()
    }

    /// Enqueue background fetch jobs for any newly resolved live `Texture2D` components in `store` (s-1102).
    ///
    /// Deduplicates against already-loaded, already-enqueued, and previously-failed keys so
    /// steady frames and repeated snapshots never trigger redundant HTTP requests or retry storms.
    /// When multiple `asset_uri` candidates exist for the same `(blake3, color_space)`, an
    /// authority-allowed URI is preferred so a foreign-authority URI cannot poison a valid one.
    pub(crate) fn enqueue_texture_2d_fetches_from_store(
        &self,
        store: &alchemy_shared_sim::SceneStore,
    ) {
        let requests = alchemy_shared_sim::collect_resolved_texture_2d_requests(store);
        if requests.is_empty() {
            return;
        }
        let tx = match self.texture_fetch_tx.lock() {
            Ok(guard) => guard.clone(),
            Err(_) => None,
        };
        let Some(tx) = tx else {
            return;
        };
        let assets_url = self.get_assets_url();
        // `requests` is already sorted by `(blake3, color_space, asset_uri)`.
        // Collapse adjacent entries with the same `(blake3, color_space)` and pick the first URI
        // whose authority is allowed by `assets_url` (if any).
        let mut candidates: Vec<(TextureCacheKey, Option<String>)> =
            Vec::with_capacity(requests.len());
        for req in requests {
            let key = TextureCacheKey::new(req.blake3, req.color_space);
            let allowed = match alchemy_protocol::parse_asset_uri(&req.asset_uri) {
                Ok(alchemy_protocol::AssetUriRef::Blob { authority, .. }) => {
                    asset_uri_authority_allowed(authority, &assets_url)
                }
                _ => false,
            };
            if let Some((_, existing_uri)) = candidates.last_mut().filter(|(k, _)| *k == key) {
                if allowed && existing_uri.is_none() {
                    *existing_uri = Some(req.asset_uri);
                }
            } else {
                candidates.push((key, allowed.then_some(req.asset_uri)));
            }
        }

        let Ok(mut st) = self.pending_textures.lock() else {
            return;
        };
        let generation = st.fetch_generation;
        for (key, allowed_uri) in candidates {
            if st.loaded_keys.contains(&key)
                || st.failed_keys.contains(&key)
                || st.enqueued_keys.contains(&key)
            {
                continue;
            }
            let Some(uri) = allowed_uri else {
                // All URIs for this key had disallowed/foreign authorities: skip without enqueueing
                // any network job and without poisoning `failed_keys`, so a later edit to a valid
                // authority recovers immediately.
                continue;
            };
            match tx.try_send(TextureFetchJob {
                key,
                uri,
                generation,
            }) {
                Ok(()) => {
                    st.enqueued_keys.insert(key);
                }
                Err(err) => {
                    log::warn!("Texture2D fetch channel full/closed: {err}");
                    break;
                }
            }
        }
    }

    /// Returns `true` when `key` is already loaded or marked failed in the current session.
    pub(crate) fn texture_key_settled(&self, key: &TextureCacheKey) -> bool {
        self.pending_textures
            .lock()
            .ok()
            .is_some_and(|st| st.loaded_keys.contains(key) || st.failed_keys.contains(key))
    }

    /// Generation-gated commit of a background-decoded `Texture2D` for GPU upload (s-1102).
    ///
    /// Discards the result (`false`) if `fetch_generation` advanced or the room was left
    /// (`wire_cap` cleared) while the HTTP fetch / PNG decode was in flight.
    pub fn try_apply_texture_fetch_ok(
        &self,
        key: TextureCacheKey,
        decoded: DecodedTextureRgba,
        job_generation: u64,
    ) -> bool {
        let mut st = self
            .pending_textures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if st.fetch_generation != job_generation || self.wire_cap().is_none() {
            return false;
        }
        st.enqueued_keys.remove(&key);
        let entry_bytes = decoded.rgba.len();
        if entry_bytes > TEXTURE_CACHE_DEFAULT_MAX_VRAM_BYTES {
            st.failed_keys.insert(key);
            return false;
        }
        st.failed_keys.remove(&key);
        st.loaded_keys.insert(key);
        st.next_seq = st.next_seq.wrapping_add(1).max(1);
        let seq = st.next_seq;
        st.evict_uploads_for_budget(entry_bytes);
        st.uploads_total_bytes = st.uploads_total_bytes.saturating_add(entry_bytes);
        st.uploads.push_back((seq, key, Arc::new(decoded)));
        true
    }

    /// Generation-gated failure cache insert so broken/rejected textures do not retry-loop (s-1102).
    pub fn try_mark_texture_fetch_failed(&self, key: TextureCacheKey, job_generation: u64) -> bool {
        let mut st = self
            .pending_textures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if st.fetch_generation != job_generation || self.wire_cap().is_none() {
            return false;
        }
        st.enqueued_keys.remove(&key);
        st.failed_keys.insert(key);
        true
    }

    /// Poll newly decoded textures for one `SceneGpu` surface without copying pixel buffers (s-1102).
    pub(crate) fn poll_pending_texture_uploads(
        &self,
        applied_clear_epoch: &mut u64,
        applied_seq: &mut u64,
    ) -> PolledTextureUploads {
        let Ok(st) = self.pending_textures.lock() else {
            return PolledTextureUploads {
                clear_gpu_cache: false,
                uploads: Vec::new(),
            };
        };
        let mut clear_gpu_cache = false;
        if *applied_clear_epoch != st.clear_epoch {
            *applied_clear_epoch = st.clear_epoch;
            *applied_seq = 0;
            clear_gpu_cache = true;
        }
        let mut uploads = Vec::new();
        for (seq, key, decoded) in &st.uploads {
            if *seq > *applied_seq {
                uploads.push((*key, Arc::clone(decoded)));
                *applied_seq = *seq;
            }
        }
        PolledTextureUploads {
            clear_gpu_cache,
            uploads,
        }
    }

    /// Clear texture fetch caches & bump session generation on room Leave / host-generation reset (s-1102).
    pub(super) fn clear_pending_textures_and_bump_epoch(&self) {
        let mut st = self
            .pending_textures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        st.clear_and_bump_epoch();
    }

    /// Clear texture fetch caches and bump generations on endpoint switch (s-1102).
    pub(super) fn clear_pending_textures_for_endpoint_switch(&self) {
        let mut st = self
            .pending_textures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.bump_remount_generation();
        st.clear_and_bump_epoch();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::pose_uniforms::{AssetStatusUpdate, RemountedBlake3Update};
    use alchemy_shared_sim::{
        ComponentKind, CrdtOp, OpTimestamp, PropValue, SceneStore, TextureColorSpace,
    };
    use std::sync::atomic::Ordering;

    #[test]
    fn s1102_late_texture_decode_after_remount_generation_bump_is_discarded() {
        let shared = SharedState::new_for_test();
        if let Ok(mut cap) = shared.wire_cap.lock() {
            *cap = Some("wire-cap-room-a".into());
        }
        let gen0 = shared.texture_fetch_generation();
        let key_stale = TextureCacheKey::new([0x11; 32], TextureColorSpace::Srgb);
        let key_fresh = TextureCacheKey::new([0x22; 32], TextureColorSpace::Linear);
        let decoded = DecodedTextureRgba {
            width: 1,
            height: 1,
            rgba: vec![10, 20, 30, 255],
        };

        // Leave / re-Join bumps fetch_generation and clears pending textures.
        shared.leave_room_local();
        if let Ok(mut cap) = shared.wire_cap.lock() {
            *cap = Some("wire-cap-room-b".into());
        }
        let gen1 = shared.texture_fetch_generation();
        assert_ne!(gen0, gen1);

        // Late completion from prior generation must be discarded fail-closed.
        assert!(!shared.try_apply_texture_fetch_ok(key_stale, decoded.clone(), gen0));
        assert!(!shared.texture_key_settled(&key_stale));

        // Fresh completion under current generation is accepted and polled once per surface.
        assert!(shared.try_apply_texture_fetch_ok(key_fresh, decoded, gen1));
        assert!(shared.texture_key_settled(&key_fresh));

        let mut clear_epoch = 0u64;
        let mut seq = 0u64;
        let polled = shared.poll_pending_texture_uploads(&mut clear_epoch, &mut seq);
        assert!(polled.clear_gpu_cache);
        assert_eq!(polled.uploads.len(), 1);
        assert_eq!(polled.uploads[0].0, key_fresh);

        // Second poll with unchanged state returns empty without re-uploading.
        let polled_again = shared.poll_pending_texture_uploads(&mut clear_epoch, &mut seq);
        assert!(!polled_again.clear_gpu_cache);
        assert!(polled_again.uploads.is_empty());
    }

    #[test]
    fn s1102_clear_meshes_does_not_discard_inflight_texture_fetch() {
        let shared = SharedState::new_for_test();
        if let Ok(mut cap) = shared.wire_cap.lock() {
            *cap = Some("wire-cap-room-a".into());
        }
        let tex_gen = shared.texture_fetch_generation();
        let mesh_gen = shared.remount_generation.load(Ordering::SeqCst);
        // GLB-less rooms trigger ClearMeshes which bumps remount_generation for meshes only.
        assert!(shared.try_apply_world_remount_clear_meshes(
            mesh_gen,
            RemountedBlake3Update::Clear,
            AssetStatusUpdate::Unchanged,
        ));
        assert_ne!(shared.remount_generation.load(Ordering::SeqCst), mesh_gen);
        assert_eq!(shared.texture_fetch_generation(), tex_gen);

        let key = TextureCacheKey::new([0x33; 32], TextureColorSpace::Srgb);
        let decoded = DecodedTextureRgba {
            width: 1,
            height: 1,
            rgba: vec![255, 0, 0, 255],
        };
        assert!(shared.try_apply_texture_fetch_ok(key, decoded, tex_gen));
        assert!(shared.texture_key_settled(&key));
    }

    #[test]
    fn s1102_enqueue_prefers_allowed_authority_over_foreign_uri_for_same_key() {
        let shared = SharedState::new_for_test();
        if let Ok(mut url) = shared.assets_url.lock() {
            *url = "https://assets.example.com".into();
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        shared.set_texture_fetch_tx(Some(tx));

        let hex = "aa".repeat(32);
        let foreign = format!("alch://a-evil.example.org/blob/{hex}");
        let valid = format!("alch://assets.example.com/blob/{hex}");

        let mut store = SceneStore::new();
        let ts = OpTimestamp::new(1, 1);
        for (node, cid, uri) in [(1u32, 10u64, foreign), (2u32, 20u64, valid.clone())] {
            assert!(store
                .apply(CrdtOp::SpawnNode {
                    node,
                    parent: None,
                    ts,
                })
                .is_success());
            assert!(store
                .apply(CrdtOp::AttachComponent {
                    owner: node,
                    component_id: cid,
                    kind: ComponentKind::Texture2D,
                    ts,
                })
                .is_success());
            assert!(store
                .apply(CrdtOp::SetComponentProperty {
                    component_id: cid,
                    prop_key: alchemy_protocol::edit_field_id::TEXTURE_2D_ASSET_URI,
                    value: PropValue::Bytes(uri.into_bytes()),
                    ts,
                })
                .is_success());
        }

        shared.enqueue_texture_2d_fetches_from_store(&store);
        let Ok(job) = rx.try_recv() else {
            panic!("expected allowed URI job to be enqueued");
        };
        assert_eq!(job.uri, valid);
        assert!(rx.try_recv().is_err());
    }
}
