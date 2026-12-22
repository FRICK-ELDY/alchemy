//! Atlas texture creation, bind-group assembly, and raw buffer allocation.
//!
//! Guarantees: Tier-1 MSDF / raster / Tier-2 R8 atlases are initialized cleanly
//! (no uninitialized texel flash) and bind groups match the WGSL binding layout.
//! Non-guarantees: dirty-rect scheduling or FontSystem sharing across Tier-2 slots.

use alchemy_ui_text::TIER2_ATLAS_SIZE;

use super::super::msdf::{bake_raster_atlas, bake_static_atlas, ATLAS_SIZE};
use super::pipeline_builders::{FRAME_DYNAMIC_ALIGN, FRAME_UNIFORM_SIZE};

/// Dash vs boards Tier2 atlas (CPU pack flags + GPU upload slot · issue #316).
///
/// | Variant | WGSL binding | Glyph flags |
/// |:---|:---|:---|
/// | [`Self::Boards`] | `@binding(6)` `tier2_atlas` | [`alchemy_ui_text::FLAG_TIER2_RASTER`] |
/// | [`Self::Dash`] | `@binding(7)` `tier2_dash_atlas` | boards flags \| [`alchemy_ui_text::FLAG_TIER2_DASH`] |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier2GpuSlot {
    /// KB / candidates / Context.
    Boards,
    /// Dash chrome+page.
    Dash,
}

impl Tier2GpuSlot {
    /// Extra bits OR'd onto Tier2Atlas-emitted [`alchemy_ui_text::FLAG_TIER2_RASTER`].
    #[inline]
    pub fn flags_or(self) -> u8 {
        match self {
            Self::Boards => 0,
            Self::Dash => alchemy_ui_text::FLAG_TIER2_DASH,
        }
    }
}

/// Fixed RGBA8 catalog thumbnail atlas edge (512×512 = 8×8 tiles of 64×64 = 1 MiB VRAM · s-992).
pub const THUMBNAIL_ATLAS_SIZE: u32 = 512;

#[derive(Clone, Copy)]
pub(super) struct AtlasBind<'a> {
    pub(super) msdf_view: &'a wgpu::TextureView,
    pub(super) msdf_samp: &'a wgpu::Sampler,
    pub(super) raster_view: &'a wgpu::TextureView,
    pub(super) tier2_view: &'a wgpu::TextureView,
    pub(super) tier2_dash_view: &'a wgpu::TextureView,
    pub(super) thumbnail_view: &'a wgpu::TextureView,
}

fn upload_rgba_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    pixels: &[u8],
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: ATLAS_SIZE,
            height: ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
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
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(ATLAS_SIZE * 4),
            rows_per_image: Some(ATLAS_SIZE),
        },
        wgpu::Extent3d {
            width: ATLAS_SIZE,
            height: ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

pub(super) fn create_msdf_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (wgpu::TextureView, wgpu::Sampler) {
    // Copy static glyphs, then stamp the official mark into the free quadrant (x0137).
    let mut pixels = bake_static_atlas().to_vec();
    if let Err(err) = super::super::brand::blit_brand_mark_into_atlas(&mut pixels) {
        eprintln!("spatial_lens: brand mark blit failed: {err}");
    }
    let view = upload_rgba_atlas(device, queue, "spatial-lens-msdf-atlas", &pixels);
    let samp = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("spatial-lens-msdf-samp"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Nearest,
        ..Default::default()
    });
    (view, samp)
}

pub(super) fn create_raster_atlas(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    upload_rgba_atlas(
        device,
        queue,
        "spatial-lens-raster-atlas",
        bake_raster_atlas(),
    )
}

pub(super) fn create_tier2_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: TIER2_ATLAS_SIZE,
            height: TIER2_ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    // Clear to transparent coverage so unset texels do not flash.
    let zeros = vec![0u8; (TIER2_ATLAS_SIZE * TIER2_ATLAS_SIZE) as usize];
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &zeros,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(TIER2_ATLAS_SIZE),
            rows_per_image: Some(TIER2_ATLAS_SIZE),
        },
        wgpu::Extent3d {
            width: TIER2_ATLAS_SIZE,
            height: TIER2_ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

pub(super) fn create_thumbnail_atlas(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("spatial-lens-thumbnail-atlas"),
        size: wgpu::Extent3d {
            width: THUMBNAIL_ATLAS_SIZE,
            height: THUMBNAIL_ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let zeros = vec![0u8; (THUMBNAIL_ATLAS_SIZE * THUMBNAIL_ATLAS_SIZE * 4) as usize];
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &zeros,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(THUMBNAIL_ATLAS_SIZE * 4),
            rows_per_image: Some(THUMBNAIL_ATLAS_SIZE),
        },
        wgpu::Extent3d {
            width: THUMBNAIL_ATLAS_SIZE,
            height: THUMBNAIL_ATLAS_SIZE,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

pub(super) fn make_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    panels: &wgpu::Buffer,
    prims: &wgpu::Buffer,
    atlas: AtlasBind<'_>,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("spatial-lens-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: frame,
                    offset: 0,
                    size: std::num::NonZeroU64::new(FRAME_UNIFORM_SIZE),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: panels.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: prims.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(atlas.msdf_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::Sampler(atlas.msdf_samp),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(atlas.raster_view),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::TextureView(atlas.tier2_view),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(atlas.tier2_dash_view),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(atlas.thumbnail_view),
            },
        ],
    })
}

pub(super) fn make_lod1_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    frame: &wgpu::Buffer,
    panels: &wgpu::Buffer,
    bake: &wgpu::TextureView,
    samp: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("spatial-lens-lod1-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: frame,
                    offset: 0,
                    size: std::num::NonZeroU64::new(FRAME_UNIFORM_SIZE),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: panels.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(bake),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(samp),
            },
        ],
    })
}

pub(super) fn make_mip_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    src: &wgpu::TextureView,
    samp: &wgpu::Sampler,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("spatial-lens-mip-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(src),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(samp),
            },
        ],
    })
}

pub(super) fn empty_storage(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(64),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(super) fn empty_uniform(device: &wgpu::Device, label: &str, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(FRAME_DYNAMIC_ALIGN),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}
