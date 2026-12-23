//! wgpu texture upload and `(blake3, color_space)` GPU cache with 1×1 fallbacks (s-1042).

use crate::asset_decode_budget::AssetDecodeBudget;

use super::decode::{
    decode_texture2d_rgba, wgpu_format_for_color_space, DefaultTextureKind, TextureCacheKey,
    TextureDecodeError, TEXTURE_CACHE_DEFAULT_MAX_EDGE, TEXTURE_CACHE_DEFAULT_MAX_ENTRIES,
    TEXTURE_CACHE_DEFAULT_MAX_VRAM_BYTES,
};
use super::index::TextureCacheIndex;

struct GpuTextureEntry {
    // 未結線 (s-1042): TextureView が参照する wgpu::Texture 所有権保持
    #[allow(dead_code)]
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

fn upload_rgba8_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    rgba: &[u8],
    format: wgpu::TextureFormat,
    label: &str,
) -> GpuTextureEntry {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width.saturating_mul(4)),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    GpuTextureEntry { texture, view }
}

/// `(blake3, color_space)`-keyed GPU texture cache with `AssetDecodeBudget` guard and 1×1 fallbacks (s-1042 / s-1044).
// 未結線 (s-1042 / s-1044): バイナリ非同期 Texture2D fetch からの upload 呼び出しは後続スライスで結線
#[allow(dead_code)]
pub struct GpuTextureCache {
    default_white_srgb: GpuTextureEntry,
    default_white_linear: GpuTextureEntry,
    default_flat_normal: GpuTextureEntry,
    index: TextureCacheIndex<GpuTextureEntry>,
    max_texture_edge: u32,
    generation: u64,
}

// 未結線 (s-1042 / s-1044): バイナリ非同期 Texture2D fetch からの upload 呼び出しは後続スライスで結線
#[allow(dead_code)]
impl GpuTextureCache {
    /// Allocate 1×1 default fallback textures and an empty cache with production caps.
    #[must_use]
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self::with_caps(
            device,
            queue,
            TEXTURE_CACHE_DEFAULT_MAX_ENTRIES,
            TEXTURE_CACHE_DEFAULT_MAX_VRAM_BYTES,
        )
    }

    /// Allocate 1×1 default fallback textures and an empty cache with custom entry/VRAM caps.
    #[must_use]
    pub fn with_caps(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        max_entries: usize,
        max_vram_bytes: usize,
    ) -> Self {
        let default_white_srgb = upload_rgba8_texture(
            device,
            queue,
            1,
            1,
            &DefaultTextureKind::WhiteSrgb.rgba_pixel(),
            DefaultTextureKind::WhiteSrgb.wgpu_format(),
            "texture-cache-default-white-srgb",
        );
        let default_white_linear = upload_rgba8_texture(
            device,
            queue,
            1,
            1,
            &DefaultTextureKind::WhiteLinear.rgba_pixel(),
            DefaultTextureKind::WhiteLinear.wgpu_format(),
            "texture-cache-default-white-linear",
        );
        let default_flat_normal = upload_rgba8_texture(
            device,
            queue,
            1,
            1,
            &DefaultTextureKind::FlatNormal.rgba_pixel(),
            DefaultTextureKind::FlatNormal.wgpu_format(),
            "texture-cache-default-flat-normal",
        );
        let max_texture_edge = device
            .limits()
            .max_texture_dimension_2d
            .min(TEXTURE_CACHE_DEFAULT_MAX_EDGE);
        Self {
            default_white_srgb,
            default_white_linear,
            default_flat_normal,
            index: TextureCacheIndex::new(max_entries, max_vram_bytes),
            max_texture_edge,
            generation: 0,
        }
    }

    /// Monotonic generation bumped whenever cached entries are inserted or cleared (s-1044).
    #[inline]
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// True when `key` is currently resident in GPU memory.
    #[inline]
    #[must_use]
    pub fn contains_key(&self, key: &TextureCacheKey) -> bool {
        self.index.contains_key(key)
    }

    /// Borrow a resident texture view without mutating LRU order, or fall back to `fallback` (s-1044).
    #[inline]
    #[must_use]
    pub fn view_or_default(
        &self,
        key: Option<TextureCacheKey>,
        fallback: DefaultTextureKind,
    ) -> &wgpu::TextureView {
        if let Some(k) = key {
            if let Some(entry) = self.index.get(&k) {
                return &entry.view;
            }
        }
        self.default_view(fallback)
    }

    /// Borrow one of the built-in 1×1 default fallback views.
    #[inline]
    #[must_use]
    pub fn default_view(&self, kind: DefaultTextureKind) -> &wgpu::TextureView {
        match kind {
            DefaultTextureKind::WhiteSrgb => &self.default_white_srgb.view,
            DefaultTextureKind::WhiteLinear => &self.default_white_linear.view,
            DefaultTextureKind::FlatNormal => &self.default_flat_normal.view,
        }
    }

    /// Resolve a cached view if resident (refreshing LRU), otherwise return the `fallback` 1×1 view.
    #[must_use]
    pub fn get_or_default(
        &mut self,
        key: Option<TextureCacheKey>,
        fallback: DefaultTextureKind,
    ) -> &wgpu::TextureView {
        if let Some(k) = key {
            if self.index.touch(&k) {
                if let Some(entry) = self.index.get(&k) {
                    return &entry.view;
                }
            }
        }
        self.default_view(fallback)
    }

    /// Return a cached view on hit without re-decoding, or decode + upload under `budget` on miss.
    pub fn insert_encoded_bytes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: TextureCacheKey,
        encoded_bytes: &[u8],
        budget: &mut AssetDecodeBudget,
    ) -> Result<&wgpu::TextureView, TextureDecodeError> {
        if !self.index.touch(&key) {
            let decoded = decode_texture2d_rgba(encoded_bytes, self.max_texture_edge, budget)?;
            let vram_bytes = decoded.vram_bytes();
            if !self.index.can_admit(vram_bytes) {
                return Err(TextureDecodeError::ExpandedBytesExceeded {
                    bytes: vram_bytes,
                    max_bytes: self.index.max_vram_bytes(),
                });
            }
            let format = wgpu_format_for_color_space(key.color_space);
            let entry = upload_rgba8_texture(
                device,
                queue,
                decoded.width,
                decoded.height,
                &decoded.rgba,
                format,
                "texture-2d-cached",
            );
            if !self.index.insert(key, entry, vram_bytes) {
                return Err(TextureDecodeError::ExpandedBytesExceeded {
                    bytes: vram_bytes,
                    max_bytes: self.index.max_vram_bytes(),
                });
            }
            self.generation = self.generation.wrapping_add(1);
        }
        match self.index.get(&key) {
            Some(stored) => Ok(&stored.view),
            None => Err(TextureDecodeError::DecodeFailed(
                "inserted texture entry missing".into(),
            )),
        }
    }

    /// Resolve or decode/upload `key`; fail closed to `fallback` 1×1 view on any budget/decode error.
    pub fn resolve_or_insert_encoded_bytes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: TextureCacheKey,
        encoded_bytes: &[u8],
        budget: &mut AssetDecodeBudget,
        fallback: DefaultTextureKind,
    ) -> &wgpu::TextureView {
        if !self.index.touch(&key) {
            match decode_texture2d_rgba(encoded_bytes, self.max_texture_edge, budget) {
                Ok(decoded) => {
                    let vram_bytes = decoded.vram_bytes();
                    if !self.index.can_admit(vram_bytes) {
                        log::warn!(
                            "texture cache rejected upload before GPU allocation ({vram_bytes} B > cap {} B); falling back to {:?}",
                            self.index.max_vram_bytes(),
                            fallback
                        );
                    } else {
                        let format = wgpu_format_for_color_space(key.color_space);
                        let entry = upload_rgba8_texture(
                            device,
                            queue,
                            decoded.width,
                            decoded.height,
                            &decoded.rgba,
                            format,
                            "texture-2d-cached",
                        );
                        if !self.index.insert(key, entry, vram_bytes) {
                            log::warn!(
                                "texture cache rejected upload ({vram_bytes} B > cap {} B); falling back to {:?}",
                                self.index.max_vram_bytes(),
                                fallback
                            );
                        } else {
                            self.generation = self.generation.wrapping_add(1);
                        }
                    }
                }
                Err(err) => {
                    log::warn!("texture decode failed ({err}); falling back to {fallback:?}");
                }
            }
        }
        self.index
            .get(&key)
            .map_or_else(|| self.default_view(fallback), |entry| &entry.view)
    }

    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    #[inline]
    #[must_use]
    pub fn total_vram_bytes(&self) -> usize {
        self.index.total_vram_bytes()
    }

    pub fn clear(&mut self) {
        if !self.index.is_empty() {
            self.index.clear();
            self.generation = self.generation.wrapping_add(1);
        }
    }
}
