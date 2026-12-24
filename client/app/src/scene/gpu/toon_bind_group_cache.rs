//! Cached `@group(1)` Toon material bind groups keyed by resident texture slots & GLB baseColor (s-1044).
//!
//! # Guarantees
//! - Steady frames with unchanged resident texture slots reuse existing `wgpu::BindGroup`
//!   entries with zero per-frame bind group allocations.
//! - Unset, non-resident, disabled, or invalid `Texture2D` slots collapse cleanly to `None`
//!   so all-default materials hit the pre-allocated `toon_default_bg` directly.
//! - Explicit resident `LilToonMaterial.BaseColorTex` takes precedence over a `StaticMesh`
//!   GLB embedded `baseColorTexture`; when `BaseColorTex` is absent, the GLB texture is bound
//!   instead of locking to `toon_default_bg`.
//! - Entries are bounded by `MAX_TOON_BIND_GROUP_CACHE_ENTRIES` and invalidated whenever
//!   `GpuTextureCache::generation()` advances or world GLB meshes are replaced.
//!
//! # Non-guarantees
//! - Custom sampler variations per texture slot.

use std::collections::HashMap;

use crate::material::{DefaultTextureKind, GpuTextureCache, LilToonTextureSlots, TextureCacheKey};

use super::toon_pipeline::{create_toon_material_bind_group, ToonMaterialTextureViews};

/// Maximum number of cached non-default Toon `@group(1)` bind groups.
pub(crate) const MAX_TOON_BIND_GROUP_CACHE_ENTRIES: usize = 256;

/// Canonical cache key for a non-default Toon `@group(1)` bind group (s-1044).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ToonBindGroupKey {
    /// Non-zero monotonic GPU texture ID when binding a GLB `baseColorTexture` at slot 0.
    pub glb_base_color_id: u64,
    /// `GpuTextureCache::generation()` at bind group creation time.
    pub texture_cache_gen: u64,
    /// Resident `Texture2D` keys for the 7 lilToon slots (`None` = 1×1 default fallback).
    pub slots: LilToonTextureSlots,
}

/// Resolve a [`ToonBindGroupKey`] from `slots` and optional GLB `baseColorTexture` ID.
///
/// Returns `None` when all 7 slots fall back to built-in 1×1 defaults and no GLB baseColor
/// texture applies (caller should bind `toon_default_bg` directly with zero cache lookup).
#[inline]
#[must_use]
pub(crate) fn resolve_toon_bind_group_key<F>(
    slots: LilToonTextureSlots,
    is_resident: F,
    glb_base_color_id: u64,
    texture_cache_gen: u64,
) -> Option<ToonBindGroupKey>
where
    F: Fn(&TextureCacheKey) -> bool,
{
    let filter = |opt: Option<TextureCacheKey>| opt.filter(|k| is_resident(k));
    let resolved = LilToonTextureSlots {
        base_color: filter(slots.base_color),
        normal: filter(slots.normal),
        shadow_mask: filter(slots.shadow_mask),
        emission: filter(slots.emission),
        alpha_mask: filter(slots.alpha_mask),
        matcap: filter(slots.matcap),
        outline_width_mask: filter(slots.outline_width_mask),
    };
    let effective_glb_id = if resolved.base_color.is_some() {
        0
    } else {
        glb_base_color_id
    };
    if resolved.is_empty() && effective_glb_id == 0 {
        return None;
    }
    Some(ToonBindGroupKey {
        glb_base_color_id: effective_glb_id,
        texture_cache_gen,
        slots: resolved,
    })
}

/// Select the uniform vertex/instance base color for a `StaticMesh` draw (s-1044).
///
/// Uses `[1, 1, 1, 1]` whenever a non-proxy draw binds a baseColor texture (either GLB
/// embedded `baseColorTexture` on PBS/Toon or an explicit resident Toon `BaseColorTex`),
/// preserving `wire_color` only for untextured or proxy-box draws.
#[inline]
#[must_use]
pub(crate) fn static_mesh_draw_base_color(
    use_proxy_box: bool,
    has_glb_base_color: bool,
    has_material_base_color: bool,
    wire_color: [f32; 4],
) -> [f32; 4] {
    if !use_proxy_box && (has_glb_base_color || has_material_base_color) {
        [1.0, 1.0, 1.0, 1.0]
    } else {
        wire_color
    }
}

/// GPU-independent bounded bind group cache core (testable without wgpu · s-1044).
pub(crate) struct ToonBindGroupCacheIndex<V> {
    entries: HashMap<ToonBindGroupKey, V>,
    max_entries: usize,
    last_texture_gen: u64,
    create_count: u64,
}

impl<V> ToonBindGroupCacheIndex<V> {
    #[must_use]
    pub(crate) fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(1),
            last_texture_gen: 0,
            create_count: 0,
        }
    }

    /// Borrow an existing entry without mutating the cache.
    #[inline]
    pub(crate) fn get(&self, key: &ToonBindGroupKey) -> Option<&V> {
        self.entries.get(key)
    }

    /// Clear cache at frame start only when the previous frame saturated the entry cap.
    pub(crate) fn begin_frame(&mut self) {
        if self.entries.len() >= self.max_entries {
            self.entries.clear();
        }
    }

    /// Reuse an existing entry or build a new one on miss; clears stale texture generations.
    ///
    /// When the cache is full mid-frame, existing entries prepared earlier in Phase 1 are preserved
    /// and the overflowing key returns `None` (falling back to `toon_default_bg`) until next frame.
    pub(crate) fn get_or_insert_with<F>(&mut self, key: ToonBindGroupKey, create: F) -> Option<&V>
    where
        F: FnOnce() -> V,
    {
        if key.texture_cache_gen != self.last_texture_gen {
            self.entries.clear();
            self.last_texture_gen = key.texture_cache_gen;
        }
        if !self.entries.contains_key(&key) {
            if self.entries.len() >= self.max_entries {
                return None;
            }
            let val = create();
            self.entries.insert(key, val);
            self.create_count = self.create_count.wrapping_add(1);
        }
        self.entries.get(&key)
    }

    /// Drop all entries referencing GLB mesh `baseColorTexture` views (called on mesh upsert/clear).
    pub(crate) fn invalidate_glb_meshes(&mut self) {
        self.entries.retain(|k, _| k.glb_base_color_id == 0);
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn create_count(&self) -> u64 {
        self.create_count
    }
}

/// wgpu `@group(1)` Toon bind group cache owned by [`super::init::SceneGpu`] (s-1044).
pub(super) struct ToonBindGroupCache {
    index: ToonBindGroupCacheIndex<wgpu::BindGroup>,
}

impl ToonBindGroupCache {
    #[must_use]
    pub(super) fn new() -> Self {
        Self {
            index: ToonBindGroupCacheIndex::new(MAX_TOON_BIND_GROUP_CACHE_ENTRIES),
        }
    }

    pub(super) fn begin_frame(&mut self) {
        self.index.begin_frame();
    }

    /// Resolve and ensure a cached bind group for `(slots, glb_base_color)` during Phase 1.
    ///
    /// Returns `None` when the pre-allocated `toon_default_bg` covers all slots.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure_bind_group(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        toon_uniform_buffer: &wgpu::Buffer,
        texture_cache: &GpuTextureCache,
        slots: LilToonTextureSlots,
        glb_base_color: Option<(u64, &wgpu::TextureView)>,
    ) -> Option<ToonBindGroupKey> {
        let glb_id = glb_base_color.map_or(0, |(id, _)| id);
        let key = resolve_toon_bind_group_key(
            slots,
            |k| texture_cache.contains_key(k),
            glb_id,
            texture_cache.generation(),
        )?;
        self.index.get_or_insert_with(key, || {
            let base_color = if key.slots.base_color.is_some() {
                texture_cache.view_or_default(key.slots.base_color, DefaultTextureKind::WhiteSrgb)
            } else if let Some((_, glb_view)) = glb_base_color {
                glb_view
            } else {
                texture_cache.default_view(DefaultTextureKind::WhiteSrgb)
            };
            let views = ToonMaterialTextureViews {
                base_color,
                matcap: texture_cache
                    .view_or_default(key.slots.matcap, DefaultTextureKind::WhiteSrgb),
                normal: texture_cache
                    .view_or_default(key.slots.normal, DefaultTextureKind::FlatNormal),
                shadow_mask: texture_cache
                    .view_or_default(key.slots.shadow_mask, DefaultTextureKind::WhiteLinear),
                emission: texture_cache
                    .view_or_default(key.slots.emission, DefaultTextureKind::WhiteSrgb),
                alpha_mask: texture_cache
                    .view_or_default(key.slots.alpha_mask, DefaultTextureKind::WhiteLinear),
                outline_width_mask: texture_cache.view_or_default(
                    key.slots.outline_width_mask,
                    DefaultTextureKind::WhiteLinear,
                ),
            };
            create_toon_material_bind_group(
                device,
                layout,
                sampler,
                toon_uniform_buffer,
                views,
                "toon-material-cached-bg",
            )
        })?;
        Some(key)
    }

    #[inline]
    pub(super) fn get(&self, key: &ToonBindGroupKey) -> Option<&wgpu::BindGroup> {
        self.index.get(key)
    }

    pub(super) fn invalidate_glb_meshes(&mut self) {
        self.index.invalidate_glb_meshes();
    }
}
